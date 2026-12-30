#!/bin/sh
# shellcheck disable=SC2046 # package lists split on purpose: names have no spaces
# Installs Lite from a freshly built repository in a clean container and checks it.
#
#   scripts/release/smoke-test.sh deb|rpm|apk URL SITE
#
# URL is the site as the container reaches it (http://127.0.0.1:8000 in the
# workflow), SITE the same folder on disk (for the negative tests, which need
# a broken copy). Runs as root in a fresh debian:13, fedora or alpine:3.25
# container. LITE_GPG_PUBLIC and LITE_APK_PUBLIC name the public keys
# (default: the committed ones).
#
# Checks, in order:
#   1. a wrong key and an unsigned repository are both refused;
#   2. every system package Lite names exists in the distribution;
#   3. lite-sync-server installs alone, with the published key, and answers;
#      lite-desktop does too;
#   4. two MCP servers answer `initialize`;
#   5. lite-swayfx and lite-browser (built for this distribution) install,
#      their programs find every library and lite-browser --mcp answers;
#   6. lite-happywalk and lite-oorbit (built per C library) install, start as far
#      as a machine with no display lets them and find their engine;
#   7. lite-studio's program for plug-ins runs on this C library;
#   8. everything removes cleanly.
set -eu

FMT=${1:?usage: smoke-test.sh deb|rpm|apk URL SITE}
URL=${2:?URL}
SITE=${3:?SITE}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
GPG_PUBLIC=${LITE_GPG_PUBLIC:-$ROOT/packaging/lite-archive.gpg}
GPG_PUBLIC_ASC=${LITE_GPG_PUBLIC_ASC:-$ROOT/packaging/lite-archive.asc}
APK_PUBLIC=${LITE_APK_PUBLIC:-$ROOT/packaging/lite-packages.rsa.pub}
T=$(mktemp -d)

fail() { echo "SMOKE FAIL: $*" >&2; exit 1; }
ok() { echo "ok: $*"; }

# An unsigned copy of the repository, on disk.
unsigned_copy() { # unsigned_copy <dir under SITE>
    mkdir -p "$T/unsigned"
    cp -a "$SITE/$1" "$T/unsigned/"
}

mcp_check() {
    init='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"0"}}}'
    list='{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}'
    for app in lite-calculator lite-files; do
        out=$(printf '%s\n%s\n%s\n' "$init" '{"jsonrpc":"2.0","method":"notifications/initialized"}' "$list" |
            HOME="$T/home" timeout 30 "$app" --mcp 2>"$T/$app.err") || { cat "$T/$app.err" >&2; fail "$app --mcp exited with an error"; }
        echo "$out" | grep -q '"serverInfo"' || { echo "$out" | head -c 600 >&2; fail "$app --mcp: no initialize answer"; }
        echo "$out" | grep -q '"tools"' || fail "$app --mcp: no tools/list answer"
        ok "$app --mcp answers initialize and tools/list"
    done
}

swayfx_check() {
    out=$(lite-swayfx --version 2>&1) || { echo "$out" >&2; fail "lite-swayfx --version"; }
    echo "$out" | grep -q '^swayfx version' || fail "lite-swayfx: unexpected version: $out"
    for f in /usr/lib/lite/swayfx/bin/*; do
        if ldd "$f" 2>&1 | grep 'not found'; then fail "$f: missing libraries"; fi
    done
    for f in LICENSE.swayfx LICENSE.scenefx LICENSE.wlroots; do
        [ -s "/usr/share/licenses/lite-swayfx/$f" ] || fail "lite-swayfx: no $f"
    done
    ok "lite-swayfx: $out"
}

browser_check() {
    for f in /usr/bin/lite-browser; do
        if ldd "$f" 2>&1 | grep 'not found'; then fail "$f: missing libraries"; fi
    done
    init='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"0"}}}'
    out=$(printf '%s\n' "$init" | HOME="$T/home" timeout 30 lite-browser --mcp 2>"$T/browser.err") || { cat "$T/browser.err" >&2; fail "lite-browser --mcp"; }
    echo "$out" | grep -q '"serverInfo"' || fail "lite-browser --mcp: no initialize answer"
    ok "lite-browser installs, finds its libraries and answers --mcp"
}

games_check() {
    for f in /usr/bin/lite-happywalk /usr/bin/lite-oorbit /usr/lib/lite/oorbit/oorbit; do
        [ -x "$f" ] || fail "$f not installed"
        if ldd "$f" 2>&1 | grep -i -E 'not found|error (loading|relocating)'; then fail "$f: missing libraries"; fi
    done
    [ -s /usr/lib/lite/oorbit/oorbit.pck ] || fail "lite-oorbit: no game data"
    for g in happywalk oorbit; do
        # Nothing to import here: the programs run, say so and leave with 1.
        rc=0
        out=$(HOME="$T/home" XDG_RUNTIME_DIR="$T" "lite-$g" --import 2>&1) || rc=$?
        [ "$rc" = 1 ] || fail "lite-$g --import: exit $rc: $out"
        ls /usr/share/licenses/lite-$g/LICENSES.* >/dev/null || fail "lite-$g: no licences"
    done
    # The engine itself, without a display: it loads the data and quits.
    HOME="$T/home" timeout 60 /usr/lib/lite/oorbit/oorbit --headless --quit-after 5 >"$T/engine.log" 2>&1 || { cat "$T/engine.log"; fail "Oorbit's engine"; }
    grep -E 'SCRIPT ERROR|Failed' "$T/engine.log" && fail "Oorbit's engine: script errors"
    ok "the games install, run and find their libraries"
}

# Nothing of the desktop comes with it, and it starts with nobody paired.
server_check() {
    [ "$1" = 1 ] || fail "lite-sync-server brought other packages of Lite"
    [ -s /etc/lite-sync-server.conf ] || fail "lite-sync-server: no configuration"
    export LITE_SYNC_SERVER_DATA="$T/server" LITE_SYNC_SERVER_SOCKET="$T/server.sock"
    lite-sync-server serve 2>"$T/server.err" &
    pid=$!
    for _ in 1 2 3 4 5 6 7 8 9 10; do [ -S "$T/server.sock" ] && break; sleep 0.5; done
    out=$(lite-sync-server status) || { cat "$T/server.err" >&2; fail "lite-sync-server status"; }
    kill "$pid"
    wait "$pid" 2>/dev/null || true
    echo "$out" | grep -q 'not paired' || fail "lite-sync-server: $out"
    unset LITE_SYNC_SERVER_DATA LITE_SYNC_SERVER_SOCKET
    ok "lite-sync-server installs alone and runs"
}

# Of the two programs that run Studio's plug-ins, the one for this C library starts.
studio_check() {
    libc=glibc
    [ "$FMT" != apk ] || libc=musl
    for l in glibc musl; do
        [ -x "/usr/lib/lite/lite-studio-host-$l" ] || fail "lite-studio: no lite-studio-host-$l"
    done
    out=$("/usr/lib/lite/lite-studio-host-$libc" scan /none.clap 2>&1) || { echo "$out" >&2; fail "lite-studio-host-$libc scan"; }
    ok "lite-studio-host-$libc runs"
}

files_check() {
    for f in /usr/bin/lite-session /usr/bin/lite-bar /usr/bin/lite-calculator /etc/lite/sway-config \
        /usr/share/wayland-sessions/lite.desktop /usr/share/lite/icons /usr/sbin/lite-powerctl \
        /usr/share/licenses/lite-calculator/LICENSES.crates.txt.gz; do
        [ -e "$f" ] || fail "$f not installed"
    done
    for f in Roboto-Regular.ttf DejaVuSans.ttf DejaVuSansMono.ttf; do
        p=$(find /usr/share/fonts -name "$f" | head -1)
        [ -n "$p" ] || fail "$f not installed"
        echo "font: $p"
    done
    ok "files and fonts in place"
}

# The experimental session installs beside Lite's own and leaves its files alone.
experimental_check() { # experimental_check <install command...>
    "$@" lite-experimental >"$T/exp.log" 2>&1 || { cat "$T/exp.log" >&2; fail "lite-experimental does not install"; }
    for f in /usr/bin/lite-experimental /usr/bin/lite-thread /usr/bin/lite-phone /etc/lite/sway-config-experimental \
        /usr/share/wayland-sessions/lite-experimental.desktop /usr/lib/lite/experimental/bin/lite-chat /usr/lib/lite/experimental/bin/lite-mail /usr/lib/lite/experimental/share/lite/i18n/lite-photos/it.json; do
        [ -e "$f" ] || fail "$f not installed"
    done
    ! grep -q lite-thread /etc/lite/sway-config || fail "Lite's own session names the thread"
    # (A copy: Alpine's own has a file capability that containers do not grant.)
    cp "$(command -v sway)" "$T/sway"
    WLR_BACKENDS=headless WLR_RENDERER=pixman XDG_RUNTIME_DIR="$T" "$T/sway" -C -c /etc/lite/sway-config-experimental >"$T/exp.log" 2>&1 || { cat "$T/exp.log" >&2; fail "sway does not accept the experimental configuration"; }
    ok "lite-experimental installs beside Lite"
}

mkdir -p "$T/home"
case $FMT in
deb)
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    # 1. Refused: signed by a key apt was not told to trust, and not signed at all.
    mkdir -p "$T/empty"
    unsigned_copy apt
    rm -f "$T/unsigned/apt/dists/lite/InRelease" "$T/unsigned/apt/dists/lite/Release.gpg"
    for src in "deb [signed-by=/usr/share/keyrings/debian-archive-keyring.gpg] $URL/apt lite main" \
        "deb [signed-by=$GPG_PUBLIC] file:$T/unsigned/apt lite main"; do
        echo "$src" > "$T/neg.list"
        if apt-get update -qq -o Dir::Etc::SourceList="$T/neg.list" -o Dir::Etc::SourceParts="$T/empty" 2>"$T/neg.err"; then
            apt-cache policy lite-icons | grep -q 'Candidate: [0-9]' && fail "apt accepted: $src"
        fi
        grep -E 'NO_PUBKEY|Missing key|not signed|verification failed' "$T/neg.err" >/dev/null || { cat "$T/neg.err"; fail "unexpected error for: $src"; }
        ok "apt refuses: $src"
    done
    # 3. The real thing, as the install instructions say.
    install -m 0644 "$GPG_PUBLIC" /usr/share/keyrings/lite-archive.gpg
    echo "deb [signed-by=/usr/share/keyrings/lite-archive.gpg] $URL/apt lite main" > /etc/apt/sources.list.d/lite.list
    apt-get update -qq 2>"$T/up.err"; cat "$T/up.err"
    grep -q '^[WE]:' "$T/up.err" && fail "apt-get update warned"
    # 2. Every dependency, recommendation and suggestion resolves to a real package.
    # The one virtual name there is: the build of the shared lite-ui that apps were made for.
    abi=$(apt-cache show --no-all-versions lite-ui 2>/dev/null | sed -n 's/^Provides: *\(lite-ui-abi-[0-9a-f]*\).*/\1/p')
    missing=$(for p in $(apt-cache pkgnames lite-); do apt-cache depends "$p"; done | grep -E '^ +[A-Za-z|]+: <' | grep -vF "<${abi:-no-shared-lite-ui}>" || true)
    [ -z "$missing" ] || { echo "$missing"; fail "names that are not Debian packages"; }
    ok "every dependency name exists in Debian"
    apt-get install -y -qq --no-install-recommends lite-sync-server >/dev/null
    server_check "$(dpkg-query -W -f '${Package}\n' 'lite-*' | wc -l)"
    [ -f /usr/lib/systemd/system/lite-sync-server.service ] || fail "no systemd unit"
    apt-get install -y -qq --no-install-recommends lite-desktop >/dev/null
    ok "lite-desktop installed ($(dpkg-query -W -f '${Version}' lite-desktop))"
    if apt-cache show lite-experimental >/dev/null 2>&1; then experimental_check apt-get install -y -qq --no-install-recommends; fi
    files_check
    mcp_check
    apt-get install -y -qq lite-swayfx >/dev/null
    swayfx_check
    apt-get install -y -qq lite-browser >/dev/null
    browser_check
    apt-get install -y -qq --no-install-recommends lite-happywalk lite-oorbit >/dev/null
    games_check
    apt-get install -y -qq --no-install-recommends lite-studio >/dev/null
    studio_check
    apt-get purge -y -qq $(dpkg-query -W -f '${Package}\n' 'lite-*') >/dev/null
    [ -z "$(ls /usr/bin/lite-* /usr/lib/lite 2>/dev/null)" ] || fail "files left after purge"
    ok "purged"
    ;;
rpm)
    repo() { # repo <id> <baseurl> <gpgkey>
        printf '[%s]\nname=%s\nbaseurl=%s\nenabled=1\ngpgcheck=1\nrepo_gpgcheck=1\ngpgkey=%s\n' "$1" "$1" "$2" "$3" > "/etc/yum.repos.d/$1.repo"
    }
    # 1. Refused: a repository signed by a key other than the one dnf was given
    # (a throwaway one), and one whose repomd.xml is not signed. dnf then drops
    # the repository: the package is not found.
    export GNUPGHOME="$T/gnupg"
    mkdir -m 700 "$GNUPGHOME"
    gpg --batch -q --passphrase '' --quick-gen-key 'Other <other@example.invalid>' ed25519 sign never 2>/dev/null
    gpg --batch --armor --export > "$T/other.asc"
    unset GNUPGHOME
    unsigned_copy rpm
    rm -f "$T/unsigned/rpm/repodata/repomd.xml.asc"
    repo lite-wrongkey "$URL/rpm" "file://$T/other.asc"
    repo lite-unsigned "file://$T/unsigned/rpm" "file://$GPG_PUBLIC_ASC"
    for r in lite-wrongkey lite-unsigned; do
        if dnf install -y -q --repo="$r" lite-icons </dev/null >"$T/neg.err" 2>&1; then fail "dnf accepted $r"; fi
        grep -q -i -E 'no match for argument|signature|openpgp|gpg' "$T/neg.err" || { cat "$T/neg.err"; fail "unexpected error for $r"; }
        ok "dnf refuses $r"
        rm -f "/etc/yum.repos.d/$r.repo"
    done
    # 3. The published lite.repo, pointed at the local copy.
    sed -e "s#https://askscience.github.io/lite-packages#$URL#g" \
        -e "s#^gpgkey=.*#gpgkey=file://$GPG_PUBLIC_ASC#" "$ROOT/packaging/site/lite.repo" > /etc/yum.repos.d/lite.repo
    # 2. Every name an rpm requires, recommends or suggests is provided in Fedora.
    for f in "$SITE"/rpm/packages/*.rpm; do
        rpm -qp --qf '[%{REQUIRENAME}\n][%{RECOMMENDNAME}\n][%{SUGGESTNAME}\n]' "$f" 2>/dev/null
    done | awk 'NF {print $1}' | grep -v -E '^(rpmlib\(|/|lite-)' | sort -u > "$T/names"
    for n in $(cat "$T/names"); do
        [ -n "$(dnf repoquery -y -q --whatprovides "$n" </dev/null 2>/dev/null | head -1)" ] || fail "nothing in Fedora provides $n"
    done
    ok "every dependency name exists in Fedora ($(wc -l < "$T/names") names)"
    # Slow mirrors: several at once, and leave one that crawls.
    printf 'max_parallel_downloads=10\nminrate=200k\ntimeout=15\n' >> /etc/dnf/dnf.conf
    dnf install -y -q --setopt=install_weak_deps=False lite-sync-server </dev/null >"$T/dnf.log" 2>&1 || { cat "$T/dnf.log"; fail "dnf install lite-sync-server"; }
    server_check "$(rpm -qa 'lite-*' | wc -l)"
    [ -f /usr/lib/systemd/system/lite-sync-server.service ] || fail "no systemd unit"
    dnf install -y -q --setopt=install_weak_deps=False lite-desktop </dev/null >"$T/dnf.log" 2>&1 || { cat "$T/dnf.log"; fail "dnf install"; }
    ok "lite-desktop installed ($(rpm -q lite-desktop))"
    if dnf -q list --available lite-experimental >/dev/null 2>&1; then experimental_check dnf install -y -q --setopt=install_weak_deps=False; fi
    rpm -q --qf '%{NAME}: %{RSAHEADER:pgpsig}\n' lite-calculator
    files_check
    mcp_check
    dnf install -y -q lite-swayfx </dev/null >"$T/dnf.log" 2>&1 || { cat "$T/dnf.log"; fail "dnf install lite-swayfx"; }
    swayfx_check
    dnf install -y -q lite-browser </dev/null >"$T/dnf.log" 2>&1 || { cat "$T/dnf.log"; fail "dnf install lite-browser"; }
    browser_check
    dnf install -y -q --setopt=install_weak_deps=False lite-happywalk lite-oorbit </dev/null >"$T/dnf.log" 2>&1 || { cat "$T/dnf.log"; fail "dnf install the games"; }
    games_check
    dnf install -y -q --setopt=install_weak_deps=False lite-studio </dev/null >"$T/dnf.log" 2>&1 || { cat "$T/dnf.log"; fail "dnf install lite-studio"; }
    studio_check
    dnf remove -y -q $(rpm -qa --qf '%{NAME}\n' 'lite-*') >"$T/dnf.log" 2>&1 || { cat "$T/dnf.log"; fail "dnf remove"; }
    [ -z "$(ls /usr/bin/lite-* /usr/lib/lite 2>/dev/null)" ] || fail "files left after removal"
    ok "removed"
    ;;
apk)
    apk add -q openssl
    only() { echo "--repositories-file /dev/null --repository $1"; }
    # 1. Refused: an index signed by another key, and an unsigned index.
    mkdir -p "$T/otherkeys"
    openssl genrsa -out "$T/other.rsa" 2048 2>/dev/null
    openssl rsa -in "$T/other.rsa" -pubout -out "$T/otherkeys/lite-packages.rsa.pub" 2>/dev/null
    unsigned_copy apk
    (cd "$T/unsigned/apk/x86_64" && rm -f APKINDEX.tar.gz && apk index -q --no-warnings --allow-untrusted --rewrite-arch x86_64 -o APKINDEX.tar.gz -- *.apk)
    if apk add -q --no-cache --keys-dir "$T/otherkeys" $(only "$URL/apk") lite-icons 2>"$T/neg.err"; then
        fail "apk accepted an index signed by another key"
    fi
    grep -q -i -E 'untrusted|bad signature' "$T/neg.err" || { cat "$T/neg.err"; fail "unexpected error for another key"; }
    ok "apk refuses another key"
    install -m 0644 "$APK_PUBLIC" /etc/apk/keys/lite-packages.rsa.pub
    if apk add -q --no-cache $(only "$T/unsigned/apk") lite-icons 2>"$T/neg.err"; then
        fail "apk accepted an unsigned index"
    fi
    grep -q -i -E 'untrusted|bad signature' "$T/neg.err" || { cat "$T/neg.err"; fail "unexpected error for an unsigned index"; }
    ok "apk refuses an unsigned index"
    # 3. As the install instructions say (2. is apk itself: no weak dependencies,
    # so a wrong name fails the install).
    echo "$URL/apk" >> /etc/apk/repositories
    apk update -q
    apk add -q lite-sync-server
    server_check "$(apk info -q | grep -c '^lite-')"
    [ -x /etc/init.d/lite-sync-server ] || fail "no OpenRC script"
    apk add -q lite-desktop
    ok "lite-desktop installed ($(apk info -e -v lite-desktop))"
    if apk search -e lite-experimental | grep -q . >/dev/null 2>&1; then experimental_check apk add -q; fi
    files_check
    mcp_check
    apk add -q lite-swayfx
    swayfx_check
    apk add -q lite-browser
    browser_check
    apk add -q lite-happywalk lite-oorbit
    games_check
    apk add -q lite-studio
    studio_check
    apk del -q $(apk info -q | grep '^lite-')
    [ -z "$(ls /usr/bin/lite-* /usr/lib/lite 2>/dev/null)" ] || fail "files left after removal"
    ok "removed"
    ;;
*) fail "unknown format: $FMT" ;;
esac
rm -rf "$T"
echo "smoke test passed: $FMT"
