# Porting browser from LiteAura

Ported from LiteAura's `plugins/browser` (version 0.3.7). The core was
detached by `scripts/port-plugin.py` (only `widevine` came out whole) and by
hand for every module that used the plugin context; this file was then
written by hand. Running `port-plugin.py` again over this app would rewrite
this file: do not, or restore it from git afterwards (it keeps core files
edited in Lite and never touches `src/`).

## Core

Crate `lite-browser-core` in `core/`. LiteAura's `PluginCtx` became
`host::PluginCtx`: the app's own SQLite file
(`~/.local/share/lite/browser/browser.db`) with LiteAura's migrations
(002 to 009, `USER = "local"`, a one-row `travelers` table because the history
inserts check it). `shiny_plugin_sdk::db` and `errors` come from `lite-compat`.

| Module | From LiteAura | Changes |
|---|---|---|
| `bookmarks`, `downloads`, `history`, `settings`, `zoom`, `vault`, `import`, `suggest`, `sites`, `news`, `preview`, `fetch` | the same files | the host context replaced; `rt::spawn` is `tokio::spawn`; the impersonating HTTP client is `http::client_builder` (reqwest, Chrome's user agent); 107 of LiteAura's tests pass unchanged |
| `widevine` | whole | the module lives in `~/.local/share/lite/browser/widevine` |
| `target` | `routes.rs` (`normalize_input`, `Target`) with its tests | |
| `search` | | LiteAura's desktop-search hooks as no-ops (Lite's launcher reads bookmarks itself) |
| `filter` | new, on `shiny-filter-core` | the engine the request interceptor reads (cache, lists, YouTube rules, `is_blocked` with Qt's resource types, cosmetic CSS for the site and for the page's classes and ids) |
| `host`, `http` | new | the store and the HTTP client above |

`sessions` (LiteAura's process-wide registry of the shell's webviews) is
dropped: the app owns its tabs, saved to `session.json`.

## Left in LiteAura

- `routes.rs`, `plugin.rs`, `main.rs`, `lib.rs`: the HTTP server side; the app
  calls the core directly.
- `tools/mod.rs`: the agent tools, now `src/mcp.rs`.
- The web interface (`web/`): redone in lite-ui (`src/bar.rs`, `src/home.rs`,
  `src/popups.rs`).
- The page pictures of `window.md` ("The page's picture": JPEG snapshots and
  128 px tiles drawn under menus and holes, `setMask`): not needed, the menus
  are real Wayland popups above the page.
- `crates/liteaura` (the Qt shell of LiteAura's webviews): its interceptor,
  downloads, colour scheme and user agent ideas are in `qt/shell.cpp`, written
  again for a window Qt owns. Its YouTube script is `js/youtube-ads.js`, put in
  every page while the ad filter is on (`lbh_page_script`).

## The window

| LiteAura (web) | Lite |
|---|---|
| tab strip, toolbar, address bar | `bar.rs` on `lite_ui::tabs::Strip`, `TextArea`, `chrome` (controls on the left) |
| suggestions dropdown | `lite_ui::autocomplete` in a popup |
| menu, page context menu | `lite_ui::menu::ContextMenu` in a popup (submenus grow the popup) |
| History, Bookmarks, Downloads, Passwords, Import panels | `lite_ui::hudmenu` cards in a popup (`popups.rs`); the password field is `lite_ui::field::TextField` with `secret` |
| home surface (`about:home`) | `home.rs`, drawn natively: no web view until a page loads |
| link preview card | a status popup at the bottom left (`popups::paint_status`) |
| compact mode | one row under 700 px: back, address, tab count (the Tabs panel), menu |

## MCP server

`lite-browser --mcp` serves the plugin's agent tools ([docs/mcp.md](../../docs/mcp.md#lite-browser)).

- [x] `--mcp` hook first thing in `main()` (before any Wayland, theme or i18n work)
- [x] `lite-mcp` in Cargo.toml
- [x] `X-Lite-MCP=--mcp` in the desktop entry
- [x] `tests/mcp.rs`: each tool through the real server

- [x] `browser_find` (aliases: `find_in_page`, `browser_find_in_page`)
- [x] `browser_open` (aliases: `open_browser`, `browse`, `browser_goto`)
- [x] `browser_print` (aliases: `print_page`, `browser_save_pdf`)
- [x] `browser_read` (aliases: `read_page`, `browser_extract`)
- [x] `browser_search` (aliases: `search_in_browser`, `browse_search`)
- [x] `browser_zoom` (aliases: `zoom_page`, `browser_page_zoom`)

## Translations

26 catalogs: LiteAura's 175 keys under the same names, plus the app's own
`lite.browser.*` keys (name, date, crashed page, low memory notice, the page
menu's link entries), filled with `scripts/i18n-fill.py` and by hand.

## Sizes and memory

Measured on the laptop (Debian 13, Qt 6.8.2), release build, in a private
headless sway with software rendering (no GPU there), one small local page.

| What | Value |
|---|---|
| `lite-browser` binary (stripped, fat LTO) | 11 MB (Qt WebEngine is the system's, about 300 MB installed on Debian) |
| Start page only, no page opened | 126 MB PSS (225 MB RSS), one process, no Chromium helpers yet |
| One small page | 351 MB PSS: main 156, three zygotes 87, renderer 107 |
| Ad filter (EasyList and EasyPrivacy, 141 000 rules) | 6 MB on disk, loaded from the cache in 95 ms |

## Tested

- `cargo test -p lite-browser -p lite-browser-core`: the core's tests, the
  MCP tools through the real server, the page scripts.
- `scripts/browser-test.py`: the window in a private headless sway with a
  local page server acting as the proxy for made-up public names (news.test).
  It checks, by reading the computed style inside the page, that both test
  banners are hidden in a tab restored from the session and in a page opened
  later; that the ad script is never requested; that the link preview opens
  when the pointer rests on a link; that the card's top corners are rounded on
  plain sway and square in full screen.
- By hand in the same sway: tabs, suggestions, menus and submenus, zoom, the
  panels, compact mode, the context menu, find, print to PDF, a download.

## Not tested

- On the netbook (1 GB): the minimal tier switches and the tab discarding
  were not run there.
- With a GPU: the tests ran in a headless sway without a render node
  (software rendering).
- Unlocking the password vault (it checks the real login password).
- Widevine playback, downloads of real sites' files, the import
  from a real browser profile, the news (Brave Search answered 429 from the
  test machine).
- The per distribution build (`packaging/browser/build.sh`) in the Fedora and
  Alpine containers.
