# lite-feeds

News and podcast reader: RSS, Atom and JSON feeds, with folders, full-text search and offline reading.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-feeds              # the window (a running one comes forward)
lite-feeds open ID      # the window with article ID open
lite-feeds refresh      # a running window reads the database again
lite-feeds --widgets    # the desktop widgets process (Headlines)
lite-feeds --mcp        # the MCP server
```

## Use

The window has three pages, chosen at the top:

- **For you**: what is not read yet, or the newest when all is. The first article stands in the head with its picture, the others are rows.
- **Sources**: a column with the views (Unread, All, Starred, then Podcasts, Up next and Downloads) and the subscriptions by folder (folders fold) with their icon and unread count, and beside it the articles of the chosen one.
- **Saved**: the starred articles.

Rows have the picture, the title and source and age; more load near the end. An article opens as a page of its own, with a Back button. Rows scrolled past are marked read after 1.2 s when "Mark as read while scrolling" is on.

- **Top**: search (full text over every article), refresh, settings; in Sources also the topics button (folders and feeds; the ones you pin stay in a line), mark all as read, and Add a feed.
- **Right click** on a source: mark all as read, refresh, feed settings, open the website, unsubscribe (folders: rename, delete, mark all as read). On an article: read/unread, star, open the original, mark older as read; on an episode also Up next and played.
- **Reader**: the feed as an eyebrow, title, author and date, then the article
  as text through `lite_ui::richtext`: headings, paragraphs with bold, italic,
  inline code and links, lists, quotes, code blocks, rules, tables as rows,
  pictures at their own size (decoded in a worker thread, cached on disk). No
  script, style or remote font ever runs. Toolbar: star, read/unread, open the
  original, full text (fetched from the page and kept, also automatic for a
  feed with "Download full articles"). A link opens in the browser; a picture
  opens its address. Episodes show a card with Play (or Resume) and the length.
- **Add a feed**: an address, a site (its feeds are found: one is subscribed at
  once, several are offered as choices) or one of the starter suggestions for
  the system language; the folder (or a new one).
- **Feed settings**: name, address, folder, download full articles, keep read
  articles (days) and articles per feed; refresh, open website, unsubscribe.
- **Settings**: refresh interval, keep read articles, articles per feed, mark
  as read while scrolling, show pictures (off: no picture is fetched, so no site
  sees you reading), OPML import and export through `lite_ui::filechooser`.
- **Keyboard**: j/k or Down/Up the next and previous article, Space and Page Up/Down scroll (Shift+Space back), Home the top, s star, m read/unread, o or v open the original, r or Ctrl+R refresh, Shift+A mark all as read, / or Ctrl+F search, Escape closes and goes back.

Touch: a tap is a click, a finger held still is a right click, a finger moved up or down scrolls, moved sideways it drags.

At 640 px and under, the column of Sources is a page before its articles. The window opens at 1000 x 640 px and can be made as small as 320 x 400 px.

### Podcasts

Episodes have a played state, an Up next queue and downloads (to
`~/Podcasts/<podcast>/`, resumed when the window starts). Play sends an audio
episode (the download, else its address) to Music's player
(`lite-music --player`, see docs/messages.md), from where it was left; it
keeps playing with the windows closed. A video, or any episode when Music is
not installed, opens in the default app.

### Widgets

Headlines (2x2, 4x2, 4x4): the newest articles with their picture or feed
icon; 4x4 puts the newest on a picture. A tap opens the article in the window.
`config.feed` (a feed id) limits it to one feed.

### Background work

- Network on worker threads (`src/net.rs`): subscribe, refresh, extraction and
  downloads each run on a thread with its own current-thread Tokio runtime and
  wake the window through a pipe it polls. Painting never waits.
- Refresh follows the schedule in the database (`store::next_due`, each feed's
  interval and its error backoff): the window sleeps until the next feed is due.
  The widgets process refreshes too when no window runs; a lock file
  (`refresh.lock`) keeps one refresher at a time.
- Fetches send the ETag and Last-Modified the feed gave last time; a 304 only
  moves the schedule.
- Pictures (feed icons, thumbnails, article pictures) are fetched by a picture
  thread, decoded and scaled there, and kept in `~/.cache/lite/feeds/images`;
  private addresses are fetched only for a feed on a private address.
- `core/src/reach.rs` decides where a request may go: articles, pictures,
  episodes and redirects of a feed on the internet never reach this computer or
  the home network, also through a name that leads there. A feed the user added
  at home may name what is at home; one at home with a public name needs https.
- Idle is free: no timer runs except the next refresh (and a 1 s tick while a
  download shows its progress).

## Files and settings

- `~/.local/share/lite/feeds/feeds.db`: feeds, folders, articles, settings
  (LiteAura's tables and migrations).
- `~/.local/share/lite/feeds/settings.json`: the window's scope and folded folders.
- `~/.cache/lite/feeds/images`: pictures.
- `~/Podcasts`: downloaded episodes.
- `~/.config/lite/pins/`: the pinned topics.

## Messages

`show`, `open <id>`, `refresh`, `download <id>` (a download queued by the MCP
server), `pins` (read the pinned topics again), and `debug click|right X Y`, `debug scroll X Y DY`, `debug type TEXT`,
`debug key enter|esc|tab|up|down` for the screenshot tests (the headless
compositor has no pointer).

## MCP

`lite-feeds --mcp`: the plugin's tools and `feeds_pins` (the pinned topics), 17 in all ([docs/mcp.md](../../docs/mcp.md)). After a change the
window and the widgets reload. `feeds_read` without an id reads the article
open in the window (`opened` in the data folder). `podcasts_play` plays in
Music's player (a video in the system's player); `podcasts_control` drives
Music's player and keeps the speed.

## Needs

Installed with it: fonts and `lite-icons`. Optional ([packaging/packages.toml](../../packaging/packages.toml)): `alsa` and `xdg-open`. `lite-music` plays audio episodes; without it they open in the default app.

## Build

```sh
cargo build --release -p lite-feeds
cargo test -p lite-feeds -p lite-feeds-core
scripts/package.sh lite-feeds
```

`cargo test -p lite-feeds -p lite-feeds-core`: the core's tests, the article
converter, the model, pictures, the refresh lock, and `tests/mcp.rs`, which runs
every tool through the real server against feeds served by a small HTTP server
on 127.0.0.1 (RSS with an ETag and 304, Atom, a site with two feeds, a podcast
with episodes to download).

### Measurements

Laptop, headless sway, release build (see docs/performance.md for the method):

| Run | First frame | First paint | PSS | Idle CPU |
|---|---|---|---|---|
| empty, cold | 53 ms | 23 ms | 14.9 MB | 0 |
| empty, warm | 43 ms | 19 ms | 16.3 MB | 0 |
| 20 feeds, 1,000 articles, cold | 64 ms | 26 ms | 22.7 MB | 0 |
| 20 feeds, 1,000 articles, warm | 43 ms | 14 ms | 23.0 MB | 0 |
| same, an article with a picture open | | | 25.2 MB | 0 |
| Headlines widgets (4x2, 2x2, 4x4) | | | 15.3 MB | 0 |

Opening an article: 2.1 to 2.4 ms to parse and lay it out, then a 13 ms
frame for the whole window. The MCP server answers `initialize` in 3.3 ms
(4.2 MB RSS).

See [docs/apps.md](../../docs/apps.md#lite-feeds). Ported from LiteAura's `feeds` plugin: see [PORTING.md](PORTING.md). Licensed under GPL-3.0, like LiteAura.
