# Packaging

Every app is its own package, and so is the session. A system can install only
some of them: the shell works with whatever parts are there.

Lite is built once for every distribution: each app is a musl program for
generic x86-64 that loads [lite-ui](#the-shared-library) from the `lite-ui`
package, the same file in the `.deb`, the `.rpm` and the `.apk`
(the two exceptions, built per distribution because they link the
distribution's own libraries, are `lite-swayfx`, see [SwayFX](#swayfx), and
`lite-browser`, see [Browser](#browser), and the games `lite-happywalk` and `lite-oorbit`,
built per C library, see [Games](#games)). Only the package metadata differs, and it comes from one description,
[`packaging/packages.toml`](../packaging/packages.toml). The packages are
published as signed repositories for Debian 13, Fedora and Alpine 3.24 at
<https://askscience.github.io/lite-packages/>.

## Installing

Debian 13:

```sh
sudo curl -fsSLo /usr/share/keyrings/lite-archive.gpg https://askscience.github.io/lite-packages/lite-archive.gpg
echo 'deb [signed-by=/usr/share/keyrings/lite-archive.gpg] https://askscience.github.io/lite-packages/apt lite main' \
  | sudo tee /etc/apt/sources.list.d/lite.list
sudo apt update
sudo apt install lite-desktop
```

Fedora:

```sh
sudo curl -fsSLo /etc/yum.repos.d/lite.repo https://askscience.github.io/lite-packages/lite.repo
sudo dnf install lite-desktop          # asks once to import the key
```

Alpine 3.24:

```sh
doas wget -O /etc/apk/keys/lite-packages.rsa.pub https://askscience.github.io/lite-packages/lite-packages.rsa.pub
echo https://askscience.github.io/lite-packages/apk | doas tee -a /etc/apk/repositories
doas apk update
doas apk add lite-desktop foot alsa-utils iw xdg-utils wl-clipboard libnotify font-noto-emoji
doas apk add lite-swayfx      # machines with a GPU: blur behind the shell (docs/session.md)
```

apk has no recommended packages, so the extras the other formats recommend are
named in the command. Alpine also needs the setup that systemd-logind does
elsewhere (see [Differences between distributions](#differences-between-distributions)):

```sh
doas rc-update add seatd && doas rc-service seatd start
doas rc-update add dbus
doas adduser $USER seat; doas adduser $USER video; doas adduser $USER input; doas adduser $USER audio
sed "s/eev/$USER/" /usr/share/lite/doas/lite.conf | doas tee /etc/doas.d/lite.conf && doas chmod 400 /etc/doas.d/lite.conf
```

Alpine keeps no system language, so Lite starts in English; the keyboard
follows the console keymap `setup-alpine` chose (`/etc/conf.d/loadkmap`), US
when there is none. To choose the language (Italian here):

```sh
echo 'LANG=it_IT.UTF-8' | doas tee /etc/locale.conf
```

Then choose **Lite** on the login screen, or run `lite-session` on a text
console. Lite's own login screen needs greetd and gtkgreet (suggested, never
installed or enabled by the packages): see [session.md](session.md#login-screen).

`lite-desktop` pulls everything, `lite-core` the shell and the basic apps (files,
terminal, editor, photos, videos, music, PDF, calendar, clock, calculator, monitor,
print and scan, store, assistant): what the live image installs. Any single part
installs alone (`apt install lite-calculator`).

### Intel Atom netbooks

`https://askscience.github.io/lite-packages/atom/apk` holds the Alpine packages
built a second time with `scripts/package.sh -c bonnell` (SSSE3, MOVBE, code
scheduled for the in-order Atoms). Names and versions are the same as in the
common repository, so a system uses one or the other; to switch, change the line
in `/etc/apk/repositories` and run `apk upgrade --update-cache --available`.
`packaging/cpu-atom.sh` runs before each install and refuses a processor without
those instructions. Only Alpine has them: a second set of every format would not
fit on GitHub Pages (1 GB).

## The shared library

The apps that draw with lite-ui load it from the `lite-ui` package, like GTK
under GNOME: a correction of the library updates that package alone, and it is
in memory once however many apps are open. `/usr/lib/lite/` holds
`liblite_ui.so`, Rust's `libstd`, and musl's loader and `libgcc_s`; the programs
name that loader, so the same files run on every distribution.

One program cannot: the one that runs Studio's plug-ins, which are built for the
distribution's C library. `shared-build.sh` makes it twice when it builds
lite-studio, for glibc (in Debian 12's, so that newer ones run it) and for musl;
the package has both in `/usr/lib/lite/` and Studio starts the one that fits.

[`scripts/shared-build.sh`](../scripts/shared-build.sh) builds them, always in
one pinned container (`package.sh` calls it for the default target). Raising the
compiler there changes the library's symbols: every app is then released again.
The browser and the games, built against each distribution's libraries, keep
lite-ui linked in, and so do builds for other targets (`LITE_SHARED=0`).

**Compatibility.** A program holds copies of parts of the library: the layout of
its types, and the code of generic and inline functions.
[`crates/ui-abi`](../crates/ui-abi/src/main.rs) hashes exactly that, with the
compiler and the library's dependencies. `lite-ui` provides
`lite-ui-abi-<id>` and each app depends on the id it was built against, so a
library that changed under an app is never installed beside it.

| What changed in lite-ui | What to release |
|---|---|
| the inside of an ordinary function (same id) | `lite-ui` alone |
| a type, a signature, a generic or inline function, a dependency (new id) | `lite-ui` and every app that uses it |

Cargo puts a crate's version into the name of every symbol, so the library is always
compiled as the same one (`COMPILED_AS` in `crates/ui-abi`), whatever `ui/Cargo.toml` says
for the package. Raise it only together with a release of every app.

The cost: no link-time optimization for these programs, and panics unwind.

## Packages

| Package | Contents | Depends on (Recommends, Suggests) |
|---|---|---|
| lite-core | nothing: the desktop with the basic apps; its list is in `packages.toml`, and a new version of it goes out with the next package released | the shell, the basic apps, lite-icons, lite-archive-keyring |
| lite-desktop | nothing: the whole desktop | lite-session, every app, lite-icons, lite-archive-keyring |
| lite-session | session script, sway config (and its SwayFX part), login screen, root helper, rules, wallpaper | sway, dbus; Alpine: seatd, doas (lite-lock, foot, polkit, lite-swayfx; greetd, gtkgreet, swaylock) |
| lite-swayfx | SwayFX in `/usr/lib/lite/swayfx/` (`sway`, `swaymsg`, `swaynag`, default config), the launcher `/usr/bin/lite-swayfx`, the MIT licenses of SwayFX, scenefx and wlroots | the libraries it links, by soname (rpm, apk) or package (deb) |
| lite-browser | binary (desktop entry, icon, translations, widget), built per distribution | Qt 6 WebEngine and Widgets, by soname (rpm, apk) or package (deb), Chromium's helper process and Qt's Wayland plugin; not in lite-desktop |
| lite-happywalk | binary (desktop entry, icon, translations, widget), built per C library | the Wayland client library, the Vulkan loader and drivers, EGL, xkbcommon, certificates, fonts, lite-icons; not in lite-desktop |
| lite-oorbit | binary (the same), Godot's engine and the game's data in `/usr/lib/lite/oorbit/` | the Wayland libraries, GL and EGL, xkbcommon, fontconfig, ALSA's library, certificates, fonts, lite-icons; not in lite-desktop |
| lite-ui | the library the apps draw with, in `/usr/lib/lite/` ([above](#the-shared-library)); every app depends on it | nothing |
| lite-icons | the icon library in `/usr/share/lite/icons/` | nothing |
| lite-boot | the boot menu's theme, the splash, `/usr/sbin/lite-boot-setup`, `/etc/grub.d/31_lite` ([boot.md](boot.md)); deb only, not in lite-desktop | plymouth, GRUB, initramfs-tools |
| lite-t2 | settings, units and an initramfs hook for Macs with the T2 chip ([t2.md](t2.md)); deb only, not in lite-desktop | wireplumber, bankstown-lv2, lsp-plugins-lv2 |
| lite-touchbar | a Mac's Touch Bar, `lite-touchbar-keys.service`, `90-lite-touchbar.rules` ([touchbar.md](touchbar.md)); not in lite-desktop, lite-t2 brings it | lite-lock |
| lite-archive-keyring | the repository keys where apt, rpm and apk read them | nothing |
| lite-background, lite-bar, lite-dock, lite-launcher, lite-settings, lite-theme, lite-widgets | binary (desktop entry, icon, translations, widgets where the app has them) | sway, fonts, lite-icons |
| lite-quick | binary | sway, fonts, lite-icons (alsa-utils, iw) |
| lite-power | binary | sway, lite-lock, lite-session, fonts, lite-icons |
| lite-lock | binary, translations | sway, PAM's `unix_chkpwd` (libpam-modules-bin, pam, linux-pam), fonts, lite-icons |
| lite-login | binary, translations | sway, fonts, lite-icons; suggested by lite-session, needs greetd |
| lite-overview, lite-clipboard | binary, translations | sway, fonts, lite-icons |
| lite-sync | the sync service ([sync.md](sync.md)); no window, no texts of its own | fonts, lite-icons |
| lite-phone | the phone's window and service ([phone.md](phone.md)), desktop entry, icon, translations; `hold`: not released yet | fonts, lite-icons (lite-chat, lite-clipboard) |
| lite-sync-server | a server for lite-sync ([sync-server.md](sync-server.md)): binary, `/etc/lite-sync-server.conf`, a systemd unit (Debian, Fedora) or an OpenRC script (Alpine) | nothing; not in lite-desktop |
| lite-chat | binary, desktop entry, icon | curl, fonts, lite-icons (xdg-utils, lite-voice) |
| lite-files | binary, desktop entry, icon | fonts, lite-icons (xdg-utils; poppler-utils, ffmpeg) |
| lite-photos | binary, desktop entry, icon | fonts, lite-icons (xdg-utils; ffmpeg) |
| lite-music, lite-feeds | binary, desktop entry, icon | fonts, lite-icons (alsa-utils, xdg-utils) |
| lite-videos | binary, desktop entry, icon | curl, ffmpeg, fonts, lite-icons (alsa-utils, xdg-utils); yt-dlp is never packaged: the app downloads it ([video.md](video.md#youtube)) |
| lite-reader | binary, desktop entry, icon | fonts, lite-icons (xdg-utils, a serif font) |
| lite-screenshot | binary, desktop entry, icon, widget | fonts, lite-icons (wl-clipboard, libnotify, xdg-utils); no grim or slurp: it reads the screen itself |
| lite-studio | binary, `/usr/lib/lite/lite-studio-host-{glibc,musl}` (runs its plug-ins, linked to the system's C library), desktop entry, icon, widget | fonts, lite-icons (alsa-utils) |
| lite-recorder | binary, desktop entry, icon, widget | fonts, lite-icons (ffmpeg: only for exports other than FLAC and WAV) |
| lite-capture | binary, desktop entry, icon, widget | ffmpeg, fonts, lite-icons (libnotify, xdg-utils; pulseaudio-utils, lite-browser, lite-voice) |
| lite-store | binary, desktop entry, icon, `libexec/lite/lite-store-repo`, its polkit action, the repository keys in `share/lite/store/keys/` | fonts, lite-icons (the package service, polkit, AppStream data, lite-polkit-agent) |
| lite-keyboard | binary, desktop entry, icon | sway, ca-certificates (its dictionaries come over HTTPS), fonts, lite-icons |
| lite-installer | binaries (window and `lite-installer-helper`), desktop entry, icon, its polkit action; on hold, deb only, live image only | `installer-tools` |
| lite-polkit-agent | binary, desktop entry (hidden) | fonts, lite-icons (polkit) |
| every other app | binary, desktop entry, icon | fonts, lite-icons (xdg-utils where it opens links) |
| lite-voice | the speech daemon (Vosk and eSpeak NG linked in), eSpeak NG's data for 26 languages in `share/lite/voice/` | nothing (alsa-utils: `arecord` when a sound server holds the card) |

The names of the system packages, checked against Debian 13, Fedora 45 and
Alpine 3.24:

| Role | Debian 13 | Fedora | Alpine 3.24 |
|---|---|---|---|
| compositor | sway | sway | sway |
| password check of the lock | libpam-modules-bin | pam | linux-pam |
| fonts | fonts-roboto-unhinted, fonts-dejavu-core | google-roboto-fonts, dejavu-sans-fonts, dejavu-sans-mono-fonts | font-roboto, font-dejavu |
| serif font (Reader) | in fonts-dejavu-core | dejavu-serif-fonts | in font-dejavu |
| colour emoji (Recommends) | fonts-noto-color-emoji | google-noto-color-emoji-fonts | font-noto-emoji |
| Chinese, Japanese, Korean (Suggests) | fonts-noto-cjk | google-noto-sans-cjk-vf-fonts | font-noto-cjk |
| session bus | dbus | dbus-daemon | dbus |
| seat | systemd-logind (nothing to add) | systemd-logind | seatd |
| power actions | polkitd (Recommends) | polkit (Recommends) | doas |
| terminal | foot | foot | foot |
| volume, sound | alsa-utils | alsa-utils | alsa-utils |
| Wi-Fi name | iw | iw | iw |
| AI chat | curl | curl | curl |
| opening links | xdg-utils | xdg-utils | xdg-utils |
| PDF thumbnails | poppler-utils | poppler-utils | poppler-utils |
| video | ffmpeg | ffmpeg-free | ffmpeg |
| clipboard pictures (Screenshot) | wl-clipboard | wl-clipboard | wl-clipboard |
| notifications from the command line | libnotify-bin | libnotify | libnotify |
| microphone and desktop sound names (Capture) | pulseaudio-utils | pulseaudio-utils | pulseaudio-utils |
| login screen | greetd, gtkgreet | greetd, gtkgreet | greetd, greetd-gtkgreet |
| package service (store) | packagekit | PackageKit | apk-polkit-rs |
| password prompt (store) | polkitd | polkit | polkit, polkit-elogind (and elogind running) |
| app catalogue (store) | appstream, apt-config-icons, apt-config-icons-large | appstream-data | alpine-appstream-downloader (run it once) |

The apps ported from LiteAura carry their MCP server in the same binary
(`--mcp`, [mcp.md](mcp.md)); their desktop entries carry `X-Lite-MCP=--mcp`,
which is how clients find them, so a package must install the entry unchanged.
Nothing else is installed for it: the tool cache is written per user in
`~/.cache/lite/mcp/` and follows each binary's modification time and size. The
`lite-mcp` library is linked in; its `lite-mcp` command is a developer tool and
is not packaged.

Every app package also carries its AppStream metainfo in
`/usr/share/metainfo/<package>.metainfo.xml` (written by
`scripts/release/appstream.py` while packaging; needs python3), so lite-store
and any software centre show Lite's apps with their names, descriptions in 26
languages, screenshots and release notes. A program an app runs as root
through pkexec goes in `data/libexec/` (installed in `libexec/lite/`), its
polkit action in `data/*.policy` (`/usr/share/polkit-1/actions/`) and files it
reads in `data/keys/` (`share/lite/<app>/keys/`). In `packages.toml`, `tier`
(minimal, mid, strong, gpu) and `memory` (MiB) of a package go into its
metainfo for lite-store's hardware check ([store.md](store.md#lites-apps)).

Each package also installs its README and the GPL-3.0 license. Beside it,
`LICENSES.crates.txt.gz` holds the licences of every Rust crate linked into the
program, with the fonts they embed (`scripts/release/crate-licenses.py`, run by
`scripts/package.sh`), and lite-voice adds those of its native libraries
(`voice/native/licenses/`). Files under
`/etc` are configuration files (kept when changed: `dpkg` conffiles, rpm
`%config(noreplace)`; apk keeps a changed file and writes the new one as
`.apk-new`). No package runs a script on install or removal.

## Differences between distributions

The same files are installed everywhere, and the session finds out at run time
what the system has:

| What | Debian, Fedora (systemd) | Alpine (OpenRC) | Where it is decided |
|---|---|---|---|
| seat for sway | systemd-logind | seatd (`LIBSEAT_BACKEND=seatd` when `/run/seatd.sock` exists) | `lite-session`, `lite-greeter` |
| restart, shut down, suspend | `systemctl`, allowed by polkit to the active session | `doas -n lite-powerctl` (or `sudo -n`) with the rule in `/usr/share/lite/doas/lite.conf` | `core/src/system.rs` (`/run/systemd/system`) |
| Wi-Fi and Bluetooth radio on/off | NetworkManager or BlueZ over D-Bus, else `/dev/rfkill` | `/dev/rfkill` when writable, else `doas -n lite-powerctl rfkill` (or `sudo -n`) | `sys/src/rfkill.rs`, `sys/src/helper.rs` |
| brightness | sysfs when writable (video group, udev rule), else logind's `SetBrightness` | sysfs: the user must be in `video` | `core/src/system.rs` |
| language, keyboard layout | `/etc/default/locale`, `/etc/default/keyboard` (Debian); `/etc/locale.conf`, `/etc/vconsole.conf` (Fedora) | `/etc/conf.d/loadkmap`, `/etc/locale.conf`; English (US) otherwise | `session/session-env.sh` |
| fonts | Roboto, DejaVu and Noto Color Emoji folders of each distribution; every other font by looking into the files | | `ui/src/text.rs`, `emoji.rs`, `fonts.rs` |

What is left, and only documented:

- **Alpine needs setup by hand**: services (`seatd`, `dbus`, a udev daemon for
  libinput), the groups `seat`, `video`, `input` and `audio`, and the doas rule
  for the power menu (it names one user, so no package can install it). On
  Debian and Fedora logind does all of this.
- **No weak dependencies in apk**: Recommends and Suggests exist only in the
  `.deb` and the `.rpm`; the Alpine command above names the extras.
- **greetd is only suggested** on every distribution: Debian's greetd enables
  and starts itself on install, which would take the login screen away from a
  display manager already there. To use Lite's login screen, set
  `command = "lite-greeter"` in greetd's own `/etc/greetd/config.toml` and keep
  its `user` line (`_greetd` on Debian, `greetd` on Fedora and Alpine). On
  Alpine that user also needs the `seat`, `input` and `video` groups.
- **The graphics clock rule** (`90-lite-gpu-clock.rules`, Intel i915 only) applies
  from the next boot, or after `udevadm trigger -s drm`.
- **The udev rule** (`/usr/lib/udev/rules.d/90-lite-backlight.rules`) applies from
  the next boot, or after `udevadm trigger -s backlight`.
- **Fedora with SELinux enforcing** has not been tried with Lite's login
  screen; the session itself runs as the user like any sway session.

## How a release works

Everything runs in GitHub Actions in the source repository,
[`.github/workflows/publish.yml`](../.github/workflows/publish.yml). Nothing is
published from a developer machine.

| Trigger | What runs |
|---|---|
| tag `v<version>` | publish what a run by hand built from the same commit; without one: build, packages, repositories, install tests, publish |
| Actions, "Publish Lite packages", Run workflow | the same; publishes only with **publish** ticked |

The jobs:

0. **plan**: checks that a tag is `v` + the version of `lite-desktop` in
   `packaging/packages.toml`, and looks for an earlier run on exactly this commit
   whose four repositories passed their install tests and are still kept
   (`scripts/release/earlier-run.py`). With one, jobs 1 to 3 are skipped and
   **publish** takes its repositories, byte for byte what was tried.
1. **build** (ubuntu runner, cargo cache): `scripts/package.sh -p /usr`, one
   cargo build of every app for `x86_64-unknown-linux-musl` (C code with
   `musl-gcc`), one `.tar.gz` per package.
2. **repo**, once per format, each in its own job:
   - `scripts/release/nfpm-configs.py` unpacks the archives and writes one nfpm
     config per package, with each format's dependencies under `overrides`;
   - in the distribution's own container (`debian:13`, `fedora:latest`,
     `alpine:3.25`) `scripts/release/build-repo.sh` checks the signing key
     against the committed public key, runs nfpm (pinned version, checksum
     checked) and writes the signed repository with that distribution's tools
     (`dpkg-scanpackages` and `apt-ftparchive`, `createrepo_c`, `apk index` and
     `abuild-sign`);
   - in a **fresh** container of the same image `scripts/release/smoke-test.sh`
     serves the repository over http and checks that a repository signed by
     another key and an unsigned one are refused, that every system package
     name the packages use exists in that distribution, that `lite-desktop`
     installs with the published key, that `lite-calculator --mcp` and
     `lite-files --mcp` answer `initialize` and `tools/list`, and that
     everything removes cleanly.
   The job also installs `lite-swayfx` and checks that `lite-swayfx --version`
   runs, that no library is missing and that its licenses are there.
3. **swayfx** and **browser**, once per format, before **repo**:
   `packaging/swayfx/build.sh` and `packaging/browser/build.sh` in the
   distribution's container ([SwayFX](#swayfx), [Browser](#browser)), kept in
   the Actions cache; **repo** takes their archives. The install test also
   installs `lite-browser`, checks that it finds its libraries and that
   `lite-browser --mcp` answers `initialize`.
   **games** and **games-musl** build lite-happywalk and lite-oorbit once per C
   library ([Games](#games)), cached the same way; the test installs both,
   runs them as far as a machine with no display lets them and lets Oorbit's
   engine load its data.
4. **publish**, only when all three passed and publishing was asked:
   `scripts/release/site.sh` adds the index page, the keys, `lite.repo` and
   `SHA256SUMS`; the site is pushed to `askscience/lite-packages` as one commit
   on `main`, replacing the previous one (GitHub Pages serves `main`), so the
   repository stays small. There is no GitHub release: a deploy key may not
   push workflow files, so `lite-packages` cannot run a release workflow, and
   the signed repositories are the way to install anyway.

To release, building once:

```sh
# 1. The last commit: versions raised, lite-desktop's in packaging/packages.toml too.
git push origin work/<version>          # check.yml: every test
# 2. The packages of that commit, signed and installed, not published:
gh workflow run publish.yml --ref work/<version> -f publish=false
# 3. Try its programs (artifacts lite-archives, lite-archives-atom), then tag the same
#    commit: online in some minutes. Another commit, even an empty one, builds again.
git push origin HEAD:master && git tag v<version> && git push origin v<version>
```

The repositories are kept five days for step 3. A tag without step 2, or after
that, builds and tests everything itself.

Actions minutes (free, the repository is public; its runners have 4 CPUs): the
build is the bulk. The **swayfx** jobs cost about 5
to 10 minutes each when they build (three in parallel, billed separately) and
under a minute when the cache has the archive (same script and distribution
release). On a 16-thread laptop a build from
nothing takes 18 minutes, most of it fat-LTO links, the longest (Reader) about
10 minutes on one core; on the runner expect about 45 minutes from an empty
cache and about 20 with the cargo cache. Each format then takes about 4 to 5
minutes (installing sway and its dependencies in the test container is most of
it) and publishing 1 to 2: about 35 billed minutes per release with a warm
cache, about 60 with a cold one. There is no CI on every push: a build of the
release binaries costs most of a release, and pushes are many a day; run the
workflow by hand instead (publish off). Artifacts are kept one day, the signed
repositories (`site-*`) five.

A release also keeps what did not change: a package whose version and release are already online goes out as
that very file (`LITE_KEEP`), so installed systems fetch only what has a new version. What changes a package,
its code, a shared library in it, its dependencies or the distribution it is built on, must therefore raise
its version or release.

## What every package says about itself

- **Changelog**: `<folder>/store/changes.json` (`packaging/changes/<package>.json` for a package without a folder),
  newest release first, `en` required (`scripts/release/changes.py`). It becomes the deb and rpm changelogs and the
  releases software centres show. A new version gets its entry in the same commit.
  [`CHANGELOG.md`](../CHANGELOG.md) and `docs/changelog.json` gather them all (`scripts/release/changelog.py`, run
  after writing one); [liteaura.eu/changelog](https://liteaura.eu/changelog/) reads the JSON from master.
- **Descriptions**: a synopsis of at most 70 characters and the app's own long description.
- **Copyright**: deb packages carry `/usr/share/doc/<package>/copyright`.
- **Software centres**: every app's AppStream data, installed in `/usr/share/metainfo` and published in the
  repositories themselves (DEP-11 for apt, `appstream.xml.gz` for dnf), so an app shows before it is installed.
- **Screenshots**: `apps/<x>/store/screenshots/*.png` (`.jpg` where photographs make a PNG large), taken at scale 2:
  2560x1600, 1600x1200 and 840x1520 px. Taken again only when the interface changes radically.

## One package on its own

[`publish-one.yml`](../.github/workflows/publish-one.yml) publishes a single package without releasing all of Lite:

```sh
# The package's version raised (apps/<app>/Cargo.toml) and committed to master.
git push origin HEAD:rehearse/lite-studio-v0.2.6   # optional: the same, publishing nothing
# several: git tag -a rehearsal-1 -m "TAG TAG"; git push origin rehearsal-1 HEAD:rehearse/rehearsal-1
git tag lite-studio-v0.2.6 && git push origin lite-studio-v0.2.6
```

It builds that package (with its Atom build), takes the published site, replaces the package in the deb, rpm,
apk and Atom repositories, signs their indexes again, installs Lite from them on the distributions of a whole
release and publishes. The other packages stay as they are.

After a rehearsal the publication compiles nothing again: `scripts/release/reuse-build.py` takes the
rehearsal's archives when only files that reach no archive changed since (they are kept for a day).
Without one, the programs for any processor are those the check of the branch built and tested.
`shared-cache.yml` keeps the dependencies compiled for master, where every tag finds them.

Any package can go this way: every app under `apps/` without being listed anywhere, lite-browser, the games,
lite-voice, lite-session and lite-icons. A package never published before also gets a new revision of
`lite-desktop` (same version), so installed systems receive it. A change in a shared library (`ui/`, `core/`)
reaches only the packages that are built again: publish each, or release all of Lite.

Several at once go in one round: an annotated tag `batch-<when>` whose message lists their tags
(`lite-lock-v0.1.3 lite-music-v0.3.0`) builds them together and writes, tries and publishes the repositories once.
lite-browser and the games keep a tag each.

## SwayFX

`lite-swayfx` is [SwayFX](https://github.com/WillPower3309/swayfx) (sway with
blur, shadows and rounded corners; MIT), which lite-session starts instead of
sway on machines with a GPU ([session.md](session.md#compositor)). Unlike the
rest of Lite it links the system's libraries (libinput, libdrm, Mesa, pango,
wayland), so it is built in each distribution's own container by
[`packaging/swayfx/build.sh`](../packaging/swayfx/build.sh):

```sh
packaging/swayfx/build.sh deb|rpm|apk OUT    # as root in debian:13, fedora:43, alpine:3.24
# OUT/lite-swayfx-<version>-<fmt>.tar.gz   the files, laid out from /
# OUT/lite-swayfx-<version>-<fmt>.depends  what the programs link, one per line
```

The pins (sources checked by SHA-256, in the script):

| Format | SwayFX | scenefx | wlroots | Why |
|---|---|---|---|---|
| deb (Debian 13) | 0.5.3 (sway 1.11) | 0.4.1 | 0.19.3, built in | Debian 13 has wayland 1.23 and libdrm 2.4.124, older than SwayFX 0.6 needs (1.24, 2.4.129), and wlroots 0.18 only |
| rpm (Fedora 43 and newer) | 0.6.2 (sway 1.12) | 0.5 | 0.20.3, built in | One package for every Fedora, and each has a wlroots of another series |
| apk (Alpine 3.24) | 0.6.2 (sway 1.12) | 0.5 | 0.20.3, built in | Alpine 3.24 has wlroots 0.19 only |

- Everything goes in `/usr/lib/lite/swayfx` (prefix of the meson build) plus
  `/usr/bin/lite-swayfx`, which puts that `bin/` first on `PATH` (so the
  `swaymsg` and `swaynag` sway runs are SwayFX's) and runs its `sway`. The
  distribution's sway is never touched; both can be installed.
- The Fedora package is built in the oldest Fedora still supported
  (`fedora:43`; raise it in `publish.yml` and `check.yml` when that one ends):
  what it links there is in the newer ones too, not the other way round. One
  library breaks that rule, libdisplay-info (`.so.2` in 43, `.so.3` in 45): it
  is built in. The
  install test runs on that release and on `fedora:latest`. lite-browser's
  package follows the same rule.
- scenefx is in no distribution and is always linked in statically. wlroots is
  Alpine's when it has the series SwayFX needs (any patch release: same ABI),
  else built in statically; a wlroots of another series is then removed from
  the build container, or scenefx would link both. The
  static wlroots and scenefx both define two wlroots-internal helpers (the
  same code; the shared libwlroots hides them), so the link takes
  `--allow-multiple-definition`.
- Options: DRM and libinput backends, GLES2 renderer (scenefx needs it), GBM,
  libseat; no Xwayland (as Lite's config), Vulkan, libliftoff, color
  management, swaybar, tray, man pages, completions or wallpaper. musl lacks
  glibc's `__always_inline`, which scenefx uses: the Alpine build gets it from
  a one-line header (`-include`). SwayFX's `-Werror` is off (a warning of
  newer compilers would fail a release).
- Dependencies come from the programs' `DT_NEEDED` entries: sonames on Fedora
  (`libinput.so.10()(64bit)`, rpm's own provides) and Alpine
  (`so:libinput.so.10`), the owning packages on Debian (`dpkg -S`, names that
  carry the soname). `nfpm-configs.py --format FMT` reads them from the
  `.depends` file.
- Patches in `packaging/swayfx/patches/{scenefx,swayfx}-<version>-*.patch`, one
  set per pinned version. `half-size-blur`: the last upscale of the backdrop blur, 8
  texture reads for every full size pixel, is folded into the draw that puts
  the blur on screen, which scales the half size picture with one bilinear
  read. `blur-saturation`: `blur_saturation` set the brightness, so the
  saturation stayed at 1.1 and a color correction pass always ran.
  `swayfx-0.6.2-unmapped-layers`: a closed panel keeps its surface, and SwayFX 0.6 went
  on blurring the whole screen for it; blur and shadow now go off with the surface.
  `window-capture` (both versions): a picture of a single window for
  `ext-image-copy-capture-v1`, also when it is covered or on another workspace, for
  [lite-overview](apps.md#lite-overview). wlroots 0.19 (SwayFX 0.5.3) has no source for
  windows, so the patch brings the protocol's manager; 0.20 has one, which takes a
  window only at its full size. In both the window is drawn on the GPU at the size of
  the client's buffer, up to its size at the largest scale of a screen, and again at
  most every 33 ms, only while somebody takes it and only when it changed. Without the
  patch (an older package) the overview copies the screen instead.
- Licenses: `/usr/share/licenses/lite-swayfx/LICENSE.swayfx`,
  `LICENSE.scenefx`, `LICENSE.wlroots` (MIT, each with its copyright notices)
  and a README naming the versions and sources. The package's license field is
  MIT.
- Size: 0.4 MB (Fedora, shared wlroots) to 0.8 MB (Alpine) compressed, 1.9 MB
  installed on Debian.

To raise a pin: new version, URL and SHA-256 in the script, then build it in
each container (the workflow's cache key includes the script, so the next run
builds again). Locally, without docker, the distribution images as root file
systems work as in [Testing locally](#testing-locally); the build takes 3 to 5
minutes per distribution on the laptop.

## Browser

`lite-browser` draws web pages with Qt WebEngine, which is Chromium inside
Qt: a set of shared libraries and a helper process (`QtWebEngineProcess`)
that no distribution ships static or for another C library, each built
against that distribution's Qt. So it is the one app built per distribution,
by [`packaging/browser/build.sh`](../packaging/browser/build.sh):

```sh
packaging/browser/build.sh deb|rpm|apk OUT   # as root in debian:13, fedora:43, alpine:3.24
# OUT/lite-browser-<version>-<fmt>.tar.gz   the files, laid out from /
# OUT/lite-browser-<version>-<fmt>.depends  the system packages it needs
```

- It installs the C++ compiler, `pkgconf` and Qt 6's base and WebEngine
  development packages with the distribution's package manager, Rust stable
  with rustup, then runs `scripts/package.sh -t <system target> -p /usr
  lite-browser`: the same layout as every app (binary, desktop entry, icon,
  translations, widget, metainfo). The target is the system's own: glibc on
  Debian and Fedora, musl linked dynamically on Alpine (`-C
  target-feature=-crt-static`). `LITE_BROWSER_REQUIRE_QT=1` turns a missing Qt
  into an error (otherwise the crate builds without the window, which is what
  the static build gets: `scripts/package.sh` leaves lite-browser out unless
  it is named).
- Dependencies: the binary's `DT_NEEDED` entries as for SwayFX (sonames on
  Fedora and Alpine, owning packages on Debian), plus what it runs but does
  not link: Chromium's helper process (`libqt6webenginecore6-bin` on Debian)
  and Qt's Wayland platform plugin (`qt6-wayland`, `qt6-qtwayland`).
- Not in `lite-desktop`: Qt WebEngine and its dependencies are about 300 MB
  installed. It installs alone (`apt install lite-browser`) or from lite-store.
- The workflow keeps the archive in the Actions cache per format,
  distribution release and the sources it is built from (the build script,
  `Cargo.lock`, the app and the crates it uses), so a release that changes
  none of them only restores it.

## Games

`lite-happywalk` and `lite-oorbit` ([games.md](games.md)) open the system's Vulkan
and GL drivers, which a static program cannot, so they link the C library and are built
once for each, by [`packaging/games/build.sh`](../packaging/games/build.sh):

```sh
packaging/games/build.sh glibc OUT [happywalk] [oorbit]   # as root in debian:13: deb and rpm
packaging/games/build.sh musl OUT [happywalk] [oorbit]    # as root in alpine:3.24: apk
# OUT/lite-<game>-<version>-<fmt>.tar.gz   the files, laid out from /
# OUT/lite-<game>-<version>-<fmt>.depends  the system packages it needs
# OUT/oorbit.pck                           Oorbit's data (glibc), which the musl build takes
```

- The glibc build runs on glibc 2.39 and later (Debian 13, Fedora). What the
  programs open at run time is in no `DT_NEEDED`, so their dependencies are
  written in the script, per format.
- Oorbit's engine is Godot's release template, 4.7.2. For glibc it is the
  official one: `fetch-godot.py` takes the 27 MB of the Linux template out of the
  1.2 GB archive with ranged requests, and the editor, which packs the game's
  data (`pack-oorbit.sh`), each checked by its SHA-256.
- For musl the template is built from Godot's source by `godot-musl.sh` in
  `alpine:3.24`, trimmed to what the game uses, and kept as the asset of a release
  `godot-musl-<version>-<rev>` (no `v` at the start: tags `v[0-9]*` publish);
  `build.sh` pins its SHA-256. To raise it: `GODOT_VERSION` or `GODOT_REV` in the
  script, build, upload the archive to a release of that name, put its sum in
  `GODOT_MUSL_SHA256`.
- `/usr/share/licenses/lite-<game>/` holds, besides the GPL, `LICENSES.crates.txt.gz`
  as every app, and
  `LICENSES.godot.txt` (Godot and everything in it, as the engine lists it) or
  `LICENSE.DejaVu.txt` (Happy Walk's typeface).
- `packages.toml` marks both with `tier = "gpu"`. A package with `formats` exists
  in those formats only.
- The Bevy build is long: about 10 minutes on 16 threads; expect an hour on the
  runner when the cache does not have it.

## Package description

[`packaging/packages.toml`](../packaging/packages.toml) holds:

- `[system]`: each system package by role, with its name per format;
- `[defaults]`: what every app depends on (fonts, lite-icons);
- `[package.<name>]`: `depends`, `recommends`, `suggests` (roles or
  `lite-*` names), `summary` where the package has no `Cargo.toml`, `version`
  for lite-desktop and lite-archive-keyring, `files` for packages made of
  files from the source tree, `release`, `formats` (a package that does not
  exist in all of them), `iso` (in the live image only: not brought by
  lite-desktop), and `tier` and `memory` for
  lite-store's hardware check (only in the AppStream metainfo).

Versions come from each app's `Cargo.toml`, `session/VERSION.toml` and
`icons/VERSION.toml`. `release` (default 1) is the packaging revision: raise it
when only the metadata of a package changes, so installed systems take the new
one. An app added under `apps/` is packaged with the defaults; give it a
section when it needs more. Machine code is only in the app packages (`amd64`,
`x86_64`); lite-session, lite-icons, the keyring and lite-desktop are
architecture independent.

## Repository layout

```text
index.html               install instructions
lite-archive.gpg/.asc    OpenPGP key: apt Release, rpm packages, repomd.xml
lite-packages.rsa.pub    RSA key: APKINDEX and apk packages
lite.repo                for /etc/yum.repos.d/
SHA256SUMS               every package
appstream/lite.xml.gz    AppStream catalogue of every app package (lite-store), scripts/release/appstream.py
appstream/media/<package>/  its screenshots
apt/dists/lite/{InRelease,Release,Release.gpg}
apt/dists/lite/main/binary-amd64/Packages{,.gz,.xz}   (+ by-hash)
apt/pool/main/l/<package>/*.deb
rpm/repodata/            createrepo_c, repomd.xml.asc
rpm/packages/*.rpm       each signed
apk/x86_64/APKINDEX.tar.gz, *.apk   (signed index and packages)
```

The apt suite is `lite` (not a Debian codename): the same packages serve any
release with sway.

## Keys and secrets

| Key | Public half (committed) | Secret in askscience/lite | Signs |
|---|---|---|---|
| OpenPGP, RSA 4096, fingerprint `4B9656CA2D237EB6C912718F5EB06E36B6D9A434` | `packaging/lite-archive.asc`, `packaging/lite-archive.gpg` | `LITE_GPG_PRIVATE_KEY` (armored) | apt `InRelease`/`Release.gpg`, every rpm, `repomd.xml` |
| RSA (abuild style) | `packaging/lite-packages.rsa.pub` | `LITE_APK_PRIVATE_KEY` (PEM) | `APKINDEX.tar.gz`, every apk |
| ssh deploy key | in askscience/lite-packages, Settings, Deploy keys (write) | `LITE_PACKAGES_DEPLOY_KEY` | pushes the site |

The secrets reach only the job of the format that needs them, as a file that
is deleted after signing. `build-repo.sh` refuses a private key whose public
half differs from the committed one. If the OpenPGP key ever gets a
passphrase, add it as a secret `LITE_GPG_PASSPHRASE` and pass it to the
container in the workflow; the script reads it.

Rotating a key:

1. Make the new key and commit its public half next to the old one under a new
   name, then add it to `lite-archive-keyring`'s `files` (apt reads every key in
   the keyring file: export both keys into `lite-archive.gpg`; for apk add the
   new `.rsa.pub` as a second file under `/etc/apk/keys/`), raise the keyring's
   `version` and release while still signing with the old key. Installed
   systems now trust both.
2. Replace the secret, make the new public half the one `build-repo.sh` checks
   against (`packaging/lite-archive.gpg`, `packaging/lite-packages.rsa.pub`),
   update the fingerprint here and release. On Fedora, systems that have not
   imported the new key are asked once by dnf (`gpgkey=` in `lite.repo`).
3. Once systems have taken both releases, drop the old key from the keyring.

The deploy key is replaced in lite-packages' settings and the secret; nothing
else knows it.

## Testing locally

The scripts run outside Actions too, always with throwaway keys (never the
real ones). Without docker, the distribution images can be used as root file
systems with `unshare --user --map-root-user --map-auto --mount --fork` and
`chroot` (the Alpine minirootfs, or the single layer of `debian:13` and
`fedora:latest` from Docker Hub, checked by digest), with the source tree and
the work folder bind-mounted at the same paths:

```sh
CARGO_TARGET_DIR=/var/tmp/lite-target scripts/package.sh -p /usr -o /var/tmp/lite-dist
scripts/release/nfpm-configs.py --dist /var/tmp/lite-dist --out /var/tmp/lite-nfpm
# a throwaway OpenPGP key (test.key, test.gpg, test.asc) and RSA key (test.rsa, test.rsa.pub)
export LITE_NFPM=/path/to/nfpm LITE_NFPM_DIR=/var/tmp/lite-nfpm LITE_SITE=/var/tmp/lite-site
LITE_GPG_KEY_FILE=test.key LITE_GPG_PUBLIC=test.gpg scripts/release/build-repo.sh deb   # host with dpkg-dev, apt-utils
LITE_GPG_KEY_FILE=test.key LITE_GPG_PUBLIC=test.gpg scripts/release/build-repo.sh rpm   # in Fedora
LITE_APK_KEY_FILE=test.rsa LITE_APK_PUBLIC=test.rsa.pub scripts/release/build-repo.sh apk # in Alpine
scripts/release/site.sh /var/tmp/lite-site 0.1.0
(cd /var/tmp/lite-site && python3 -m http.server 18431 --bind 127.0.0.1 &)
# then, in a fresh root file system of each distribution:
LITE_GPG_PUBLIC=test.gpg scripts/release/smoke-test.sh deb http://127.0.0.1:18431 /var/tmp/lite-site
LITE_GPG_PUBLIC=test.gpg LITE_GPG_PUBLIC_ASC=test.asc scripts/release/smoke-test.sh rpm http://127.0.0.1:18431 /var/tmp/lite-site
LITE_APK_PUBLIC=test.rsa.pub scripts/release/smoke-test.sh apk http://127.0.0.1:18431 /var/tmp/lite-site
```

`build-repo.sh` refuses a private key whose public half is not the one given,
so the real public keys need the real secrets. The workflow is checked with
`actionlint`.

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

The binaries are built once for all packages in `target/package-<cpu>/`
(under `CARGO_TARGET_DIR` when it is set). The distribution packages are made
from these archives, built with `-p /usr`.

## The icon library

`lite-icons` is data only: `icons/` (made by `scripts/sync-icons.py` from
LiteAura, [icons.md](icons.md)) installed to `<prefix>/share/lite/icons/`, where
every app finds it (also through `XDG_DATA_DIRS`). Its version is in
`icons/VERSION.toml`: raise it after a sync that changed the icons. The apps
draw no icons without it, so a distribution package of any app depends on it.

## C code and the musl target

C code is compiled with `-march` and `-mtune` of the build's processor (`x86-64`
unless `-c` names one), whatever the compiler's own default is. After the
archives, the release runs every program under `qemu-x86_64` as an old processor
(`scripts/release/cpu-test.py`).

The app cores that keep data (Clock, Notes, Tasks) build SQLite from C source
(`libsqlite3-sys` with `bundled`). For the default static target
`x86_64-unknown-linux-musl` that needs a C compiler for musl. `scripts/package.sh`
uses `x86_64-linux-musl-gcc` when it is on PATH; otherwise it uses clang with a
musl sysroot, `LITE_MUSL_SYSROOT` (default `~/.cache/lite-musl-sysroot`). A
compiler named in `CC_x86_64_unknown_linux_musl` wins over both (the release
workflow sets `musl-gcc` from Ubuntu's `musl-tools`). An Alpine minirootfs with
`musl-dev` is enough:

```sh
R=~/.cache/lite-musl-sysroot; mkdir -p $R
# alpine-minirootfs-<version>-x86_64.tar.gz from dl-cdn.alpinelinux.org, checked with its sha256
unshare --user --map-root-user --map-auto --mount --fork sh -c \
  "tar xzf alpine-minirootfs-*.tar.gz -C $R && cp /etc/resolv.conf $R/etc/ && \
   /usr/sbin/chroot $R /sbin/apk add musl-dev linux-headers"
```

## The voice engines (Vosk, eSpeak NG)

lite-voice links Vosk (with Kaldi, OpenFst, OpenBLAS and CLAPACK) and
eSpeak NG statically, so the one binary hears and speaks on every distribution
with nothing installed beside it ([voice.md](voice.md)). The C and C++ code is
not built by cargo: `voice/native/build.sh` builds it once, inside Alpine (musl,
`-march=bonnell`), from sources pinned by URL and SHA-256, and merges it into
one archive:

```sh
sh voice/native/build.sh WORK OUT     # in an Alpine root or container, about 40 minutes
# OUT: lib/liblitevoice.a, lib/libstdc++.a, lib/libgcc.a, include/,
#      share/espeak-ng-data, VERSION; beside it
#      lite-voice-native-<N>-x86_64-musl.tar.zst and its .sha256
```

`NATIVE_VERSION` in the script (now 1) names the archive; raise it when a
pinned source or a flag changes. The `offline` feature of lite-voice links it
from `LITE_VOICE_NATIVE` (default `~/.cache/lite-voice-native/<N>-<arch>-musl`,
the unpacked archive); without the feature lite-voice builds with the remote
engines only. `scripts/package.sh` builds lite-voice with the feature and puts
the eSpeak NG data in the package; `LITE_VOICE_OFFLINE=0` skips both (a
machine without the archive).

The release workflow's `voice-native` job looks for the release
`voice-native-<N>` first and downloads its archive (seconds); only when it is
missing does it build the archive in an `alpine:3.24` container and publish it
as that release, so the long build runs once per `NATIVE_VERSION`. The `build`
job unpacks it and sets `LITE_VOICE_NATIVE`.

Sizes: `liblitevoice.a` 98 MB, `libstdc++.a` 7 MB, `libgcc.a` 3.3 MB, the
eSpeak NG data 12 MB, the compressed archive 17.8 MB; the stripped lite-voice
binary 22.8 MB.

## lite-mail's litehtml

`apps/mail/page` compiles litehtml (C++) and gumbo (C) with cargo, from
`apps/mail/page/vendor`. On musl the C++ runtime goes inside the program
(`libstdc++.a` of the compiler, found by `build.rs`), so nothing is needed
beside it on any distribution: `scripts/shared-build.sh` installs Alpine's
`g++` for it. A static build outside that container (`LITE_SHARED=0`, 32-bit)
needs a musl C++ compiler in `CXX_<target>`. Their licences are in
`apps/mail/licenses`, which `scripts/package.sh` puts in the package.

## Versions

An app that is still being finished carries `hold = true` in
`packaging/packages.toml`: it is built and tested with the rest, but has no
package and is not in the store's catalog.

Each crate has its own version in its `Cargo.toml`; lite-session's is in
`session/VERSION.toml`. Raise only the version of what changed. An app that
needs a newer lite-ui or lite-core raises the `version` of that dependency.

The release number is the version of `lite-desktop` in
`packaging/packages.toml`; a tag `v<that version>` publishes it. Packages whose
version did not change are published again unchanged in content, so installed
systems do not update them.

## Publishing the libraries

`lite-ui` and `lite-core` carry both a `path` and a `version` in the apps'
dependencies, so they can be published to a registry and the apps built from it
without the workspace:

```sh
cargo publish -p lite-ui
cargo publish -p lite-core
```
