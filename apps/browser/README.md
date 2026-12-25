# lite-browser

The web browser of Lite: web pages drawn by Qt WebEngine (Chromium) in a window whose tabs,
address bar, menus, panels and start page are drawn by lite-ui in the Lite theme. Qt owns the
window, so this is the one app built per distribution.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-browser [URL]            # the window (a second start hands the URL to it)
lite-browser open URL
lite-browser search WORDS     # a search with the chosen engine
lite-browser --mcp            # the MCP server
lite-browser --render-graphic # draws a Capture project's HTML graphic (run by lite-capture)
```

## Use

- Two rows: the window controls and the open pages; back, forward, reload, the address
  field (suggestions from history, bookmarks and the search engine (`suggest`), inline
  completion), ad blocking, downloads, More (what is done with pages) and the gear (the
  browser's choices). At 640 px and under only the chosen page has its name, and
  downloads, the list of pages and More are in the gear's menu.
- The window wears the tone of the tab shown: the start page's picture, a site's
  `theme-color`, else its icon's color; neutral in private tabs and in plain greys. It
  answers `tone ask|watch|unwatch` (`src/tone.rs`) as lite-ui's own windows do.
- The start page: the time and the date over the desktop's picture, a search field (it
  goes to the address bar), the bookmarks with a cell that adds one, the related news
  with their pictures (`news`: Brave Search news for the topics the user searches, and
  the sites' feeds; the pictures from public addresses only, kept in memory) and one row
  of recent sites (the latest visits, one per site; nothing suggested).
- History, bookmarks (star in the address bar), downloads (pause, resume,
  cancel, open), the password vault (locked by the login password), import
  from Firefox, LibreWolf, Chrome, Chromium, Brave, Edge, Vivaldi and Opera.
- Incognito tabs (an off-the-record profile: no history, cookies or cache on
  disk), per-site zoom, find in page, print to a PDF in Downloads.
- Ad blocking: EasyList and EasyPrivacy compiled by the shared filter crate
  (`shiny-filter-core`), every request checked in a
  `QWebEngineUrlRequestInterceptor`, cosmetic rules (the site's rules and the
  generic ones for the classes and ids the page uses) injected after load,
  in restored tabs as in new ones. EasyList exempts `localhost` and
  `127.0.0.1` from the generic rules (`@@://127.0.0.1$generichide`), so a page
  served from there keeps its `.ad-slot` boxes while its ad requests are
  still blocked.
- Link previews: a link hovered 600 ms shows its address, then its title and
  description, fetched by `preview` (no private or local addresses: LiteAura's
  SSRF guard).
- Widevine (protected content), downloaded on demand as in LiteAura; the menu
  turns it off.
- Pages follow the Lite theme's light or dark scheme (`prefers-color-scheme`).
- Bookmarks, history and passwords can be the same on one's own computers, each when
  switched on in Settings, Sync ([docs/sync.md](../../docs/sync.md#the-browser)):
  `core/src/share.rs` seals the logins for the other vaults while this one is unlocked.
- MCP tools: `browser_open`, `browser_search`, `browser_read`, `browser_find`,
  `browser_zoom`, `browser_print` ([docs/mcp.md](../../docs/mcp.md#lite-browser)).

- `lite-browser --render-graphic`: draws an HTML graphic of a Capture project
  offscreen, frame by frame, to stdout (`src/graphic.rs`, `qt/graphic.cpp`); no window,
  no network, a throw-away profile. three.js is in `vendor/`.

| Keys | Does |
|---|---|
| Ctrl+L, Alt+D, F6 | the address field |
| Ctrl+T / Ctrl+Shift+N or Ctrl+Shift+P | new tab / new private tab |
| Ctrl+W | close the tab |
| Ctrl+Tab, Ctrl+Shift+Tab | next, previous tab |
| Ctrl+1 to Ctrl+8, Ctrl+9 | that tab, the last one |
| Alt+Left, Alt+Right | back, forward |
| Ctrl+R, F5 | reload |
| Ctrl+F; Ctrl+G, F3 (with Shift: backwards) | find; next match |
| Ctrl+= / Ctrl+- / Ctrl+0 | zoom in, out, reset |
| Ctrl+D | bookmark |
| Ctrl+H, Ctrl+J | history, downloads |
| Ctrl+P | print to a PDF |
| F11 | full screen |
| Esc | close find, leave full screen, stop loading |

A middle click on a bookmark of the start page opens it in a tab behind.

## Files and settings

| Path | What |
|---|---|
| `~/.local/share/lite/browser/browser.db` | history, bookmarks, downloads, settings, zoom levels, the password vault (sealed by the login password) |
| `~/.local/share/lite/browser/session.json` | the open tabs (not the incognito ones) |
| `~/.local/share/lite/browser/qtwebengine/` | cookies and storage of the profile |
| `~/.local/share/lite/browser/adfilter/` | the compiled filter (`engine.dat`), refreshed after 4 days |
| `~/.local/share/lite/browser/icons/` | tab icons |
| `~/.local/share/lite/browser/widevine/` | the Widevine module, when on |
| `~/.cache/lite/browser/` | the HTTP cache |

The command line's switches that start with `--` go to Chromium (after Qt's `--webEngineArgs`,
with the browser's own), for example `--proxy-server=...`. Qt ignores them all while
`QTWEBENGINE_CHROMIUM_FLAGS` is set; then the browser adds its switches to that variable
instead.

| Variable | Effect |
|---|---|
| `LITE_BROWSER_SOFTWARE=1` | software rendering even with a GPU |
| `LITE_BROWSER_SINGLE_PROCESS=1` | Chromium's single process mode |
| `LITE_BROWSER_DEBUG=1` | the Chromium switches and every page event on stderr |
| `QTWEBENGINE_CHROMIUM_FLAGS` | Chromium switches; when set, the command line's are ignored (Qt's rule) |
| `ADFILTER_DIR` | where the compiled filter is kept |
| `WIDEVINE_DIR` | where the Widevine module is kept |
| `SEARXNG_URL` | searches go to this SearXNG instance |

## Messages

A second start hands its request to the running window over the app socket: `open URL`,
`search WORDS`, `find TEXT`, `find-back TEXT`, `zoom in|out|reset|PERCENT`, `zoom-refresh`,
`print`, `refresh`, `raise`.

## MCP

`lite-browser --mcp` serves `browser_open`, `browser_search`, `browser_read`, `browser_find`,
`browser_zoom` and `browser_print` ([docs/mcp.md](../../docs/mcp.md#lite-browser)).

## Needs

The distribution's Qt 6 WebEngine and its Wayland platform plugin (about 300 MB with
Chromium); not part of `lite-desktop`. Widevine is downloaded on demand. The dependencies come
from the per distribution build ([docs/packaging.md](../../docs/packaging.md#browser)).

## Build

```sh
packaging/browser/build.sh    # in the distribution's container
cargo test -p lite-browser -p lite-browser-core
```

`scripts/browser-test.py` checks it end to end in a private headless sway.

### How it is built

```
apps/browser/
  core/   lite-browser-core: the LiteAura modules (history, bookmarks, downloads,
          news, sites, suggest, preview, vault, import, zoom, settings, sessions,
          widevine) on a SQLite file, plus filter.rs (the ad filter the
          interceptor reads) and host.rs (the store that stands in for
          LiteAura's plugin context)
  qt/     shell.h, shell.cpp: the Qt part
  src/    the app: ffi.rs (the C ABI both ways), state.rs (tabs, events,
          session), bar.rs (the chrome), home.rs (start page), pictures.rs (its
          pictures), tone.rs, popups.rs (menus,
          panels, suggestions, link preview), page.rs (scripts run in pages),
          worker.rs (tokio jobs), mcp.rs
```

Qt owns the toplevel window: a frameless `QWidget` holding two lite-ui
surfaces (the chrome above, the start page in place of a page) and the pages,
one `QWebEngineView` per tab in a `QStackedWidget`. Every lite-ui surface is a
`lite_ui::hosted::Hosted` buffer the shell shows as a `QImage` without a copy;
the shell asks Rust to paint only the area it repaints. Menus, panels and the
suggestion list are real Wayland popups (Qt `Popup` and `ToolTip` windows), so
they sit above the page as the compositor's own surfaces: no picture of the
page is ever taken. LiteAura's page snapshots (JPEG pictures and 128 px tiles
drawn under menus) and its masks and holes are not ported: they existed only
because there the page is a web view under an HTML window.

Where the compositor does not draw window corners and shadows (plain sway;
SwayFX started by lite-session draws them, see `lite_ui::app::window_frame`)
the window draws its own card like every lite-ui window: it is see-through,
keeps `lite_ui::app::FRAME` pixels around the card, paints the shadow from a
small nine-piece tile lite-ui renders (`lite_ui::hosted::frame_tile`), rounds
the toolbar's top corners over it (`lite_ui::hosted::round_top_corners`) and
keeps a strip as tall as the corner radius under the page, so the page itself
never needs a mask. Clicks on the shadow go to the window under it (the
Wayland input region). In full screen the card is square, with no margin.

The window opens at a size that fits the output like every lite-ui window
(`lite_ui::app::fit_window`: clear of the top bar, `LITE_UI_RESERVE_TOP`, with
a small gap) and shrinks again when its output gets smaller or it moves to a
smaller one. The toolbar and the start page lay the theme's panel color under
their body (`lite_ui::hosted::fill_body`), so a slightly translucent panel
color never shows the desktop through them.

Why not a lite-ui window with the page as a subsurface: Qt WebEngine renders
through Qt's own Wayland connection and surfaces; putting its surface under a
lite-ui window would need one shared `wl_display` and a Qt surface without a
role, which Qt's public API does not give. A nested compositor exporting the
page would cost a process and a copy of every frame. With Qt owning the
window, lite-ui still draws every control, and the only extra cost is copying
the damaged area into Qt's backing store.

The C ABI: `lbh_*` are the shell's functions Rust calls (views, popups,
clipboard, timers, file descriptors), `lb_*` are Rust's that the shell calls
(paint, pointer, keys, page events, downloads, the interceptor). Calls that
arrive while Rust is busy (Qt runs nested loops) are queued and run after.
The tokio worker (news, previews, history writes, the filter, imports, the
vault) wakes Qt through a pipe Qt watches; nothing runs between events.

Without Qt 6 WebEngine's development files the crate builds without the
window (only `--mcp` works): the static musl pipeline keeps building the
whole workspace. `LITE_BROWSER_NO_QT=1` forces that; `LITE_BROWSER_REQUIRE_QT=1`
makes a missing Qt an error (the per distribution build).

### Built per distribution

Qt WebEngine is Chromium inside Qt: never static, never musl from glibc, and
each distribution builds it against its own Qt. So lite-browser is the one app
built per distribution, by `packaging/browser/build.sh` in the distribution's
container (Debian 13, Fedora, Alpine), like lite-swayfx
([docs/packaging.md](../../docs/packaging.md#browser)). It links the system's
Qt 6 (6.8 on Debian 13) and is not part of `lite-desktop`.

### Memory and small machines

| Where | What |
|---|---|
| Start page | drawn by lite-ui; no `QWebEngineView` exists until a tab loads a page |
| Restored session | tabs come back with their title only and load when shown |
| Hidden tabs | frozen after a minute (no timers, no scripts); on the minimal tier (lite-hw) discarded after five minutes and reloaded when shown |
| Minimal tier | `--renderer-process-limit=1 --enable-low-end-device-mode --num-raster-threads=1`, back-forward cache off, a notice at start to keep few tabs open |
| No GPU render node | `--disable-gpu --disable-gpu-compositing` (Chromium's software path) |
| Single process | opt-in only (`LITE_BROWSER_SINGLE_PROCESS=1`): a crashing page would take the window with it |

The measured sizes and memory are in PORTING.md.

See [docs/apps.md](../../docs/apps.md#lite-browser). Ported from LiteAura's `browser`
plugin: see PORTING.md. Licensed under GPL-3.0, like LiteAura.
