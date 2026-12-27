# The app store (lite-store) and the password prompt (lite-polkit-agent)

lite-store finds, installs, updates and removes apps: every app the
distribution packages (GIMP, LibreOffice, VLC...) and Lite's own. It is Lite's
counterpart of LiteAura's Plugins window, but it installs through the
distribution's packages (deb, rpm, apk), for the whole system, never per user
when the system can do better. One binary runs on every distribution: what the
system offers is found at run time, nothing is chosen at build time.

| Part | Where |
|---|---|
| the window, the MCP server | `apps/store` (`lite-store`) |
| backends, AppStream, index, repository, tiers, test doubles | `apps/store/core` (`lite-store-core`) |
| the polkit agent and its password dialog | `apps/polkit-agent` (`lite-polkit-agent`) |
| the repository helper and its polkit action | `apps/store/data/libexec/lite-store-repo`, `apps/store/data/org.lite.store.policy` |
| Lite's AppStream data | `scripts/release/appstream.py` (metainfo per package, the catalogue in the site) |

## Package backends

At start a worker thread asks the system bus who is there, in this order:

| Backend | D-Bus name | Systems | Search and details | Changes |
|---|---|---|---|---|
| PackageKit 1.x | `org.freedesktop.PackageKit` | Debian, Ubuntu, Fedora, openSUSE, Arch and most others | `SearchNames`, `Resolve`, `GetDetails`, `GetUpdates`, `GetPackages` in transactions | `InstallPackages`, `RemovePackages`, `UpdatePackages`, `RefreshCache`; `Cancel` while `AllowCancel` |
| apk-polkit-rs | `dev.Cogitri.apkPolkit2` | Alpine (the service GNOME Software uses there) | read only, from apk's own files: `/lib/apk/db/installed` and `/var/cache/apk/APKINDEX.*.tar.gz`; `GetPackageDetails` for one package | `AddPackages`, `DeletePackages`, `UpgradePackages`, `UpdateRepositories`, with `ProgressNotification` signals |
| none | | anything without the two | | Lite's own apps only, for this user (below) |

A name counts when it is owned or can be started by the bus (a service file):
both services are started on demand. Every change is authorized by polkit
inside the service: PackageKit reports `WAITING_FOR_AUTH`, the store shows
"Waiting for the password...", polkit asks the session's agent. The store
never runs as root and never runs a package manager itself.

Operations run one at a time on the worker, with progress (stage, percent,
the package) at most ten times a second and only when it changed, and Cancel:
PackageKit cancels the transaction while it allows it, and always while it
waits for the password; apk-polkit-rs has no cancel, so there the button stays
disabled. A refusal at the password says "Cancelled" and changes nothing.

The store never waits for a password nobody can ask:

- `lite-polkit-agent` leaves a mark while it is registered,
  `$XDG_RUNTIME_DIR/lite/polkit-agent` (`<pid> <subject kind>`, or `other`
  when another desktop's agent serves the session); its supervisor removes it
  when the agent ends (`lite_store_core::agent`).
- In a Lite session (`LITE_COMPOSITOR` set) with no live mark, PackageKit
  waiting for the password is cancelled after 8 s
  (`LITE_STORE_NO_AGENT_SECS` changes it for tests), and apk-polkit-rs is not
  asked at all. polkit's own refusal while the mark is missing is reported the
  same way. The store shows an error for 8 s: "The password prompt is not
  running, so nothing was changed. Log out and back in, then try again."
  (`store.auth.noAgent`). Outside a Lite session the store cannot tell and
  waits as before.
- With an agent, the password wait ends after 5 minutes with
  `store.auth.timeout`, and Cancel stops it at any moment; a transaction that
  does not end within 5 s of the cancel is left to PackageKit and reported as
  cancelled.

### Update notifications

`lite-store --check-updates` asks the backend for the updates (PackageKit
`GetUpdates`, apk-polkit-rs `ListUpgradablePackages`: both read the cached
lists, nothing is refreshed or downloaded), and when the set differs from the
one announced last (`announced-updates` in the store's cache folder) sends
"N updates available" with the first names and an Update action to
lite-notifications; the action and a click open `lite-store updates` on the
Updates tab. When there are no updates any more it withdraws the
notification; when the set only got shorter it corrects it (`update`), without
showing it again. The Store's window does the same whenever it reads the list,
and reads it again on coming back to the Updates tab or when the package
database changes. Packages the system holds back (PackageKit's `blocked`) are
not updates. It runs no window and exits; lite-notifications starts it 3
minutes after login and every 6 hours, never while the battery saver is on
([notifications.md](notifications.md#periodic-checks)).

### Without a package service

The store says what to install, by the package manager it sees
(`/etc/apt`, `/etc/dnf`, `/etc/yum.repos.d`, `/etc/zypp`, `/etc/pacman.conf`,
`/etc/apk`; nothing is run to find out):

| System | Command shown |
|---|---|
| apt | `sudo apt install packagekit` |
| dnf | `sudo dnf install PackageKit` |
| zypper | `sudo zypper install PackageKit` |
| pacman | `sudo pacman -S packagekit` |
| apk | `doas apk add apk-polkit-rs polkit` |

Until then Lite's own apps can still be installed for the user alone, as a
last resort: they are static programs. The `user` backend downloads the app's
`.apk` from Lite's repository (a gzip'd tar), checks its SHA-256 against the
repository's `SHA256SUMS` (over HTTPS), unpacks `usr/` into
`~/.local/share/lite/apps/` (regular files only; a path that would leave the
folder is refused) and writes the desktop entry to
`~/.local/share/applications/` with `Exec` pointing there. A manifest lists
every file for Remove; updates compare versions with `SHA256SUMS`.

## Lite's repository

When the system has a package service but no entry for Lite's repository
(`askscience.github.io/lite-packages` in `/etc/apt/sources.list*`,
`/etc/yum.repos.d`, `/etc/zypp/repos.d` or `/etc/apk/repositories`), the home
page offers "Add Lite's repository". Add runs
`pkexec <prefix>/libexec/lite/lite-store-repo` (polkit action
`org.lite.store.add-repository`, `auth_admin_keep`), which writes the entry
for the package manager it finds, with the signing key shipped in
`<prefix>/share/lite/store/keys/` (no key is downloaded):

| System | Entry | Key |
|---|---|---|
| apt | `/etc/apt/sources.list.d/lite.list` (`signed-by`) | `/usr/share/keyrings/lite-archive.gpg` |
| dnf | `/etc/yum.repos.d/lite.repo` | `/etc/pki/rpm-gpg/RPM-GPG-KEY-lite` |
| zypper | `/etc/zypp/repos.d/lite.repo` | the same |
| apk | a line in `/etc/apk/repositories` | `/etc/apk/keys/lite-packages.rsa.pub` |

A second run changes nothing. Then the store refreshes the package lists and
installs `lite-archive-keyring`, so later key changes arrive as updates
([packaging.md](packaging.md#keys-and-secrets)).
`apps/store/core/tests/repo_helper.rs` runs the helper against fake roots
(`LITE_STORE_REPO_ROOT`, ignored as root).

## The catalogue: AppStream

Names, summaries, descriptions, icons, screenshots, categories, releases and
content ratings come from AppStream, the metadata every distribution ships for
its software centres. lite-store reads it itself (static musl: no
libappstream), in both formats:

| Format | Read by | Used by |
|---|---|---|
| collection XML (`.xml`, `.xml.gz`) | `appstream/xml.rs` (quick-xml, streaming) | Fedora, openSUSE, Alpine, Arch, Flathub-style catalogues |
| DEP-11 YAML (`.yml`, `.yml.gz`) | `appstream/yaml.rs` (a small reader for DEP-11's subset) | Debian, Ubuntu |

Where it looks (`sources.rs`), under `LITE_STORE_ROOT` (default `/`):

| Folder | Filled by |
|---|---|
| `/usr/share/swcatalog/{xml,yaml}` | distribution packages (Fedora's `appstream-data`) |
| `/var/lib/swcatalog/yaml` | apt with the `appstream` package (Debian, Ubuntu) |
| `/var/cache/swcatalog/{xml,yaml}` | PackageKit, dnf, `alpine-appstream-downloader` |
| `/usr/share/app-info`, `/var/lib/app-info`, `/var/cache/app-info` | the same before AppStream 1.0 |
| `/usr/share/metainfo` | installed apps' own metainfo (Lite's packages ship theirs) |

Icons: `cached` icons from `icons/<origin>/<size>/` beside the catalogue,
`local` files, `stock` names through the icon theme, `remote` URLs fetched
once and kept. Lite's apps name their glyph in the icon library
(`Lite::icon`), drawn like the dock draws them. Text is taken in the user's
language (`LITE_LANG`, `LC_ALL`, `LC_MESSAGES`, `LANG`), then the language
without its country, then English.

Without any catalogue, search still works through the backend's plain package
search, and the home page says how to get the pictures and descriptions:
`sudo apt install appstream apt-config-icons apt-config-icons-large` (Debian,
Ubuntu), `sudo dnf install appstream-data`
(Fedora), `doas apk add alpine-appstream-downloader && doas alpine-appstream-downloader`
(Alpine), `sudo pacman -S archlinux-appstream-data` (Arch).

### The index

Parsing 4,000 components takes too long for every start on the netbook, so a
worker thread builds an index once and keeps it in
`~/.cache/lite/store/index-<lang>.bin` (the entries: id, package, name,
summary, categories, icon, tier, memory, words for search) and
`details-<lang>.bin` (descriptions, screenshots, releases; read for one app at
a time). The fingerprint of the sources (paths, sizes, times) decides when it
is rebuilt. The window opens at once and fills in when the index is ready.

Screenshots and remote icons are fetched lazily by an image thread, only when
on screen, and kept as they were sent in `~/.cache/lite/store/media2` (120 MB,
oldest out; a new way of keeping them takes a new folder and `images.rs` removes
the old one). Beside a picture much larger than 1280 px lies a copy that size
(JPEG 4:4:4), so a page opens as fast as with small pictures:

| Where | Made from | Size |
|---|---|---|
| shelf, head, icons | the copy when it has the pixels, else the full picture | the device pixels it is drawn in |
| the viewer | the full picture, always | the room in the window, never a pixel of the picture larger than one logical pixel |

The app page keeps a shelf's height whatever the resolution of the pictures: one
taken at scale 2 is as large as one at scale 1, and sharper. Reductions use a
Catmull-Rom filter (`resample.rs`) that reads a PNG row by row and holds only the
rows being made: 2560x1600 never lies decoded in memory. The pictures of the
shelves stay within 8 MB, or twice the window's pixels when that is more
(`lite_ui::canvas::picture_budget`); the viewer's is one, no larger than the
window, and goes when the viewer closes. `LITE_STORE_TIMING` prints how long each took.

Pictures come over one HTTP client, four at a time at most, so a page of icons
costs one handshake; it closes when the image threads end. A picture the network
did not bring is asked for again after 15 s, then after twice as long each time;
one the server does not have is not asked for again in that session.

**Pictures that moved.** appstream-generator, which makes the media of Debian and
Ubuntu, keeps an app's pictures under `<media>/<app>/<32 hex digits>/`, and the
digits change when it makes them again. A stable release's catalogue is frozen and
goes on naming the old folder: every address of Debian 13's answers 404. On a 404 of
an address of that shape `media.rs` (in the core) reads the listing of `<media>/<app>/`,
takes the same icon from the folder there is now, or the screenshot with the same
number and the nearest width. Only names of that shape, on the same server, are
followed, and listings are read up to 256 KB. What was found lies in `media2/moved`, a
file an app: 7 days, or 6 hours when there was nothing.

On Debian and Ubuntu the packages also recommend `apt-config-icons` and
`apt-config-icons-large`: `apt update` then brings the catalogue's 64 and 128 px
icons, and the index is made again when their folders appear.

### Lite's apps

Every Lite package carries its AppStream metainfo in
`/usr/share/metainfo/<package>.metainfo.xml`, and the package site publishes
the catalogue of all of them as `appstream/lite.xml.gz` with the screenshots
under `appstream/media/`, both written by `scripts/release/appstream.py`:

| Field | From |
|---|---|
| name, summary | the desktop file (`Name`, `Comment`, their 26 languages) |
| description | the app's i18n catalogs (`plugin.<x>.meta.summary`, `plugin.<x>.meta.description`), else Cargo.toml |
| categories, keywords | the desktop file |
| screenshots | `apps/<x>/store/screenshots/*.png|jpg` (the first is the default), with width and height; `?v=` and the picture's hash end the address, so a new picture under the same name is fetched again |
| release notes | `apps/<x>/store/changes.json` (`{"version", "changes": {lang: [lines]}}`, LiteAura's format) when its version is the package's |
| `Lite::icon` | the desktop file's `X-Lite-Icon` |
| remote icon | `apps/<x>/data/lite-<x>.svg`, for an app that names no `X-Lite-Icon` (the games) |
| `Lite::tier` | `tier` in `packaging/packages.toml` (minimal, mid, strong, gpu; default minimal) |
| memory | `memory` in `packaging/packages.toml` (MiB), as `<requires><memory>` |

The store fetches the catalogue every six hours (from `LITE_STORE_REPO`,
default `https://askscience.github.io/lite-packages`), keeps it in
`~/.cache/lite/store/catalog/`, and shows Lite's apps first on the home page.
`apps/store/core/tests/lite_catalog.rs` runs the generator and reads its output
back.

## Hardware tiers

lite-hw rates the machine (minimal, mid, strong, gpu; `LITE_HW_TIER`
overrides it). An app whose `Lite::tier` is above the machine's, or whose
required memory is more than the machine has, is marked "Needs a stronger
computer" ("Needs a graphics card" when the tier it names is `gpu` and the
machine has no such card) and left out of the home page's picks; one whose
recommended memory is more is marked "May be slow on this computer". Both still
install. The MCP search returns `fits: false` for the first kind. The `gpu` tier
is lite-happywalk's and lite-oorbit's ([games.md](games.md)).

## The window

| Part | What |
|---|---|
| tabs | Explore, Installed, Updates (a badge with the count) |
| Explore | notices (no package service, no catalogue, Lite's repository), a featured app (one of Lite's that is not installed, else a known one with screenshots), Lite's apps, picks for this machine; the categories are behind the tags button beside the search, the ones the user pins (and saved searches) in a line at the top |
| search | the index by name, summary, keywords and package, then the backend's plain matches not in the catalogue |
| app page | icon, name, summary, developer, fit warnings; Install, Update, Open, Remove; Keep in the dock; screenshots (a click shows them large); description; What's new; About (version, installed, download and installed size, license, category, package, source); Website |
| Installed | the installed apps that have catalogue entries, with Open or Remove |
| Updates | every waiting update, Update all, Check for updates (refresh), progress with Cancel |
| compact (< 700 px) | icon tabs, a search button that opens the search row, one column; Back steps through the pages |

Keep in the dock writes the pin to `~/.config/lite/settings.json` and sends
`settings-changed` on the bus, as the launcher and the dock's own menu do
([messages.md](messages.md)).

Command line and messages:

```sh
lite-store                 # the window
lite-store search WORDS    # the window, searching
lite-store app PKG|ID      # the window, on one app
lite-store updates         # the window, on Updates
lite-store installed       # the window, on Installed
lite-store --mcp           # the MCP server
```

The same words are messages to a running window (`search <q>`, `app <id>`,
`updates`, `installed`, and `reload` after the MCP server changed something).

## MCP

`lite-store --mcp` serves `store_search`, `store_app`, `store_updates`
(read only), `store_install`, `store_update` and `store_remove`
(destructive): lite-chat asks the user before every change, and polkit asks the
password as for the window ([mcp.md](mcp.md#lite-store)).

## lite-polkit-agent

polkit asks for passwords through an authentication agent registered by the
session; Lite had none, so `pkexec`, PackageKit and apk-polkit-rs could not ask.
lite-polkit-agent is one:

- It starts with the session (`lite-polkit-agent` in the shell start command of `session/sway-config`),
  registers with `org.freedesktop.PolicyKit1` for the session
  (`unix-session` from `XDG_SESSION_ID` or logind; else `unix-process` for
  itself) and sleeps on the bus. The subject is `(sa{sv})` with the
  `session-id` a plain string: polkitd refuses a variant inside the variant
  ("Error parsing unix-session subject: ... of type v and type s was
  expected"); Lite 0.1.3 sent that, so the agent never registered and every
  password request failed or hung. It quits when another agent already
  answers for the session (leaving the `other` mark, above); when polkit is
  missing or refuses, it tries again after 15 s, doubling to 10 minutes, and
  registers again when polkit restarts.
- `lite-polkit-agent` with no argument is a supervisor: it runs
  `lite-polkit-agent --agent` and restarts it when it crashes (2 s doubling
  to a minute), removes the mark when it ends, and exits with the session
  (a hang-up on the Wayland socket).
- `BeginAuthentication` (only accepted from polkit's own bus name) starts
  `lite-polkit-agent --dialog`, a small lite-ui window with the request on
  stdin: the lock, polkit's message, "Asked by <program>", a choice of identity
  when several users may answer (the user first, root last, groups expanded
  from `/etc/group`), the password field, Cancel and Authenticate. Requests
  that arrive meanwhile wait in a queue. `CancelAuthentication` closes it.
- The PAM conversation runs through polkit's helper, found at run time:
  `/run/polkit/agent-helper.socket` (polkit 127 and later) or the setuid
  `polkit-agent-helper-1` (in `/usr/lib/polkit-1`, `/usr/libexec`,
  `/usr/libexec/polkit-1`, `/usr/lib/policykit-1`, `/usr/lib/polkit`,
  `/usr/lib64/polkit-1` or `/lib/polkit-1`). The helper's lines
  (`PAM_PROMPT_ECHO_OFF`, `PAM_PROMPT_ECHO_ON`, `PAM_ERROR_MSG`,
  `PAM_TEXT_INFO`, `SUCCESS`, `FAILURE`) drive the dialog; a wrong password
  says so and asks again.
- The password is never logged and goes only to the helper (the copy written
  there is zeroed); the dialog is a separate process that exits after each
  request.

Idle it is one thread on the bus: 2 MB PSS, no wake-ups.

## What each distribution needs

| | Debian, Ubuntu | Fedora | openSUSE, Arch | Alpine |
|---|---|---|---|---|
| package service | `packagekit` | `PackageKit` | `PackageKit` / `packagekit` | `apk-polkit-rs` |
| polkit | `polkitd` | `polkit` | `polkit` | `polkit` with session tracking (below) |
| catalogue | `appstream` (apt then keeps `/var/lib/swcatalog` current), `apt-config-icons` and `apt-config-icons-large` for its icons | `appstream-data` | the repositories' own (`zypper refresh`) / `archlinux-appstream-data` | `alpine-appstream-downloader`, run once and after updates |
| session tracking | systemd-logind | systemd-logind | systemd-logind | elogind |

The Lite packages recommend these (`packaging/packages.toml`: roles
`package-service`, `polkit-agent`, `appstream-data`); apk has no weak
dependencies, so on Alpine they are installed by hand:

```sh
doas apk add apk-polkit-rs polkit polkit-elogind elogind alpine-appstream-downloader
doas rc-update add elogind && doas rc-service elogind start
doas alpine-appstream-downloader     # the catalogue (again after big updates)
```

polkit needs to know which session a process belongs to: without session
tracking (polkit built without elogind) an agent can register only for its own
process, and a request from lite-store or apk-polkit-rs finds no agent. With
elogind running and polkit built for it (`polkit-elogind`), the agent
registers for the session as on Debian. seatd can stay for sway
(`LIBSEAT_BACKEND=seatd` is set by the session when `/run/seatd.sock` exists).
apk-polkit-rs is started by D-Bus on the first request. Alpine package names
change between releases: `apk search polkit apk-polkit` shows the current
ones.

## Tests without touching the system

Nothing in the tests installs, removes or updates real packages, refreshes
real caches or adds repositories:

- `lite-store-core`'s `mock` module serves fake PackageKit, apk-polkit-rs and
  polkit authorities on a private bus (`dbus-daemon --session --print-address`
  with a temporary config); `DBUS_SYSTEM_BUS_ADDRESS` points the store and the
  agent at it. `tests/backends.rs` installs, cancels and is denied through both
  backends; `tests/auth.rs` covers the password wait (no agent, a cancel while
  waiting, another desktop's agent) with the `stall` option, which keeps a
  transaction waiting for the password until it is cancelled; `apps/polkit-agent/tests/agent.rs` registers the agent, answers,
  cancels and refuses callers that are not polkit.
- `lite-store-mock` is the same as a program for manual runs:
  `lite-store-mock bus`, `packagekit ADDR [SECONDS] [deny] [stall]`, `apk ADDR`,
  `polkit ADDR`, `begin-auth ADDR`, `fake-helper USER` (polkit's helper
  protocol; the password is `secret`, used through `LITE_POLKIT_HELPER`).
- `tests/user.rs` builds `.apk` files and a `file://` repository;
  `tests/large.rs` builds a Debian-sized catalogue in both formats;
  `tests/fixtures/demo` is a small catalogue with GIMP, Inkscape, Firefox and
  Lite's apps for the window.
- Screenshots: a headless sway, `LITE_STORE_ROOT` at a demo root,
  `LITE_STORE_REPO=file://...`, a private `XDG_CACHE_HOME`, the private bus.
  `examples/vpointer.rs` is a virtual pointer that stays for scripted clicks
  (wlrctl's vanishes before the app sees it); wtype needs `-s 400` before the
  keys for the same reason.

| Variable | Effect |
|---|---|
| `LITE_STORE_ROOT` | the root the catalogues and repository entries are read under (default `/`) |
| `LITE_STORE_REPO` | Lite's repository (default `https://askscience.github.io/lite-packages`) |
| `LITE_STORE_OFFLINE` | no network: no catalogue, icon or screenshot downloads |
| `LITE_STORE_TIMING` | prints the first frame, the backend, the index and the picture times |
| `LITE_STORE_REPO_ROOT` | `lite-store-repo` writes under this root (not as root; tests) |
| `LITE_POLKIT_HELPER` | the helper program instead of polkit's (tests) |
| `LITE_POLKIT_DIALOG` | the program started for a request instead of the dialog (tests) |
| `LITE_POLKIT_ROOT` | where `/etc/passwd` and `/etc/group` are read (tests) |

## Performance

Laptop numbers (release build, a 4,000-component DEP-11 catalogue, other
builds running at the same time); the netbook is several times slower, which
is why everything heavy is on threads and cached:

| | |
|---|---|
| first frame | 3 to 17 ms (before the index) |
| index build, 4,000 components | 300 to 360 ms on a quiet laptop, 1.8 s under load, on the worker |
| index load (warm start) | 5 to 22 ms |
| search over 4,000 | 0.5 to 4 ms |
| index files | 3.3 MB (DEP-11), 2.2 MB (XML) |
| PSS, warm start, home page | 19.7 MB; 32 MB right after a cold build |
| idle CPU | 0 ticks in 10 s; 3 threads (UI, worker, idle image thread ends after 30 s) |
| lite-polkit-agent idle | 2.1 MB PSS, one thread, no wake-ups |
| MCP server | starts in 3 ms, 4.1 MB RSS, 7 tools; ~580 tokens before `store_pins` |
