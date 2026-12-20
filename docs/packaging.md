# Packaging

Every app is its own package, and so is the session. A system can install only
some of them: the shell works with whatever parts are there.

| Package | Contents | Needs |
|---|---|---|
| lite-background | binary | sway |
| lite-bar | binary | sway, fonts |
| lite-dock | binary | sway, fonts |
| lite-launcher | binary | sway, fonts |
| lite-quick | binary | sway, fonts, alsa-utils |
| lite-power | binary | sway, fonts, swaylock, lite-session (for lite-powerctl) |
| lite-settings | binary, desktop entry, icon | sway, fonts |
| lite-chat | binary, desktop entry, icon | sway, fonts, curl |
| lite-session | session script, sway config, login screen, root helper, rules | sway, seatd, dbus, greetd and gtkgreet (for the login screen), doas |
| lite-icons | the icon library in `<prefix>/share/lite/icons/` (base catalog, Infinity, FrostedGlass, indexes, notices; about 1 MB, 226 KB packed) | nothing; every app with icons needs it |

The apps ported from LiteAura (calculator, clock, notes, tasks, monitor,
contacts, calendar) carry their MCP server in the same binary (`--mcp`,
[mcp.md](mcp.md)); their desktop entries carry `X-Lite-MCP=--mcp`, which is how
clients find them, so a package must install the entry unchanged. Nothing else is
installed for it: the tool cache is written per user in `~/.cache/lite/mcp/` and
follows each binary's modification time and size. The `lite-mcp` library is
linked in; its `lite-mcp` command is a developer tool and is not packaged.

Fonts: Roboto (`font-roboto` on Alpine, `fonts-roboto` on Debian) and DejaVu
(`font-dejavu`, `fonts-dejavu`).

Each package also installs its README and the GPL-3.0 license.

## Archives

```sh
scripts/package.sh                          # every package, generic x86-64
scripts/package.sh -c bonnell               # tuned for the Atom
scripts/package.sh lite-dock lite-chat      # only these
scripts/package.sh lite-icons               # the icon library (no build)
scripts/package.sh -p /usr                  # for /usr instead of /usr/local
```

For every package it writes to `dist/`:

- `<name>-<version>-<arch>.tar.gz`: the files, laid out from `/`;
- `<name>-<version>-<arch>.MANIFEST`: the list of files.

Install one by unpacking it at `/`, remove it with its manifest:

```sh
tar -C / -xzf dist/lite-dock-0.1.0-x86_64.tar.gz
xargs rm -f < dist/lite-dock-0.1.0-x86_64.MANIFEST
```

Directories in the archives are 755 and files 644 (755 for programs), whatever
the umask of whoever builds them: `package.sh` sets `umask 022` and tar strips
group and other write bits. Unpacking into `/` then never widens `/`, `/etc` or
`/usr`. (busybox tar, as on Alpine, has no `--no-overwrite-dir`; the fixed modes
are what keep it safe.)

With `-p` the script also rewrites `/usr/local` inside the text files it ships
(session script, greeter, doas rule) to the chosen prefix. The root helper is
looked up in `/usr/local/sbin` and `/usr/sbin` at run time, so both work.

The binaries are built once for all packages in `target/package-<cpu>/`.

## The icon library

`lite-icons` is data only: `icons/` (made by `scripts/sync-icons.py` from
LiteAura, [icons.md](icons.md)) installed to `<prefix>/share/lite/icons/`, where
every app finds it (also through `XDG_DATA_DIRS`). Its version is in
`icons/VERSION.toml`: raise it after a sync that changed the icons. The apps
draw no icons without it, so a distribution package of any app depends on it.

## C code and the musl target

The app cores that keep data (Clock, Notes, Tasks) build SQLite from C source
(`libsqlite3-sys` with `bundled`). For the default static target
`x86_64-unknown-linux-musl` that needs a C compiler for musl. `scripts/package.sh`
uses `x86_64-linux-musl-gcc` when it is on PATH; otherwise it uses clang with a
musl sysroot, `LITE_MUSL_SYSROOT` (default `~/.cache/lite-musl-sysroot`). An
Alpine minirootfs with `musl-dev` is enough:

```sh
R=~/.cache/lite-musl-sysroot; mkdir -p $R
# alpine-minirootfs-<version>-x86_64.tar.gz from dl-cdn.alpinelinux.org, checked with its sha256
unshare --user --map-root-user --map-auto --mount --fork sh -c \
  "tar xzf alpine-minirootfs-*.tar.gz -C $R && cp /etc/resolv.conf $R/etc/ && \
   /usr/sbin/chroot $R /sbin/apk add musl-dev linux-headers"
```

## Versions

Each crate has its own version in its `Cargo.toml`; lite-session's is in
`session/VERSION.toml`. Raise only the version of what changed. An app that
needs a newer lite-ui or lite-core raises the `version` of that dependency.

## Distribution packages

The archives map one to one onto distribution packages. For an Alpine
`APKBUILD`, `package()` is the same steps as the script for that package, with
`pkgdir` as the root:

```sh
pkgname=lite-dock
pkgver=0.1.0
pkgrel=0
pkgdesc="Lite shell dock: pinned and running apps, with intellihide"
url="https://example.invalid/lite"
arch="x86_64"
license="GPL-3.0-only"
depends="sway font-roboto font-dejavu"
makedepends="cargo"
source="lite-$pkgver.tar.gz"
builddir="$srcdir/lite-$pkgver"

build() {
    cargo build --release --locked -p lite-dock
}

package() {
    install -Dm755 target/release/lite-dock "$pkgdir"/usr/bin/lite-dock
    install -Dm644 apps/dock/README.md "$pkgdir"/usr/share/doc/lite-dock/README.md
    install -Dm644 LICENSE "$pkgdir"/usr/share/licenses/lite-dock/LICENSE
}
```

A Debian package follows the same list of files.

## Publishing the libraries

`lite-ui` and `lite-core` carry both a `path` and a `version` in the apps'
dependencies, so they can be published to a registry and the apps built from it
without the workspace:

```sh
cargo publish -p lite-ui
cargo publish -p lite-core
```
