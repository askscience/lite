# lite-feeds

Feeds: news from RSS, Atom and JSON feeds, and podcasts.

Ported from LiteAura's `feeds` plugin: see PORTING.md. The core
(`lite-feeds-core`: parsing, discovery, conditional fetches, full-text
extraction, OPML, the SQLite store) is the plugin's own.

```sh
lite-feeds              # the window (a running one comes forward)
lite-feeds open ID      # the window with article ID open
lite-feeds refresh      # a running window reads the database again
lite-feeds --widgets    # the desktop widgets process (Headlines)
lite-feeds --mcp        # the MCP server
```

## The window

- **Side**: Unread, All, Starred, then Podcasts, Up next and Downloads when
  there is something in them; the subscriptions by folder (folders fold) with
  their icon and unread count; a warning sign on a feed whose last fetch failed.
  Right click: mark all as read, refresh, feed settings, open the website,
  unsubscribe; on a folder rename, delete, mark all as read.
- **List**: newest first, 50 rows at a time (the next 50 load near the end):
  the feed, age and length (or the episode's duration), the title (medium
  weight while unread), two lines of excerpt and a thumbnail. Episodes carry
  Play and Download (with its progress) buttons. Right click: read/unread,
  star, open the original, mark older as read; on an episode also Up next and
  played. Rows scrolled past are marked read after 1.2 s when "Mark as read
  while scrolling" is on.
- **Reader**: the feed as an eyebrow, title, author and date, then the article
  as text through `lite_ui::richtext`: headings, paragraphs with bold, italic,
  inline code and links, lists, quotes, code blocks, rules, tables as rows,
  pictures at their own size (decoded in a worker thread, cached on disk). No
  script, style or remote font ever runs. Toolbar: star, read/unread, open the
  original, full text (fetched from the page and kept, also automatic for a
  feed with "Download full articles"). A link opens in the browser; a picture
  opens its address. Episodes show a card with Play (or Resume) and the length.
- **Header**: search (full text over every article, 250 ms after the last key),
  Add a feed, mark all as read (asks when more than 10), refresh (spins while
  fetching), settings.
- **Add a feed**: an address, a site (its feeds are found: one is subscribed at
  once, several are offered as choices) or one of the starter suggestions for
  the system language; the folder (or a new one).
- **Feed settings**: name, address, folder, download full articles, keep read
  articles (days) and articles per feed; refresh, open website, unsubscribe.
- **Settings**: refresh interval, keep read articles, articles per feed, mark
  as read while scrolling, show pictures (off: no picture is fetched, so no site
  sees you reading), OPML import and export through `lite_ui::filechooser`.
- **Keyboard**: j/k or Down/Up the next and previous article, Space and Page
  Up/Down scroll the article, Home its top, s star, m read/unread, o or v open
  the original, r refresh, A mark all as read, / search, Escape closes and goes
  back.

At 700 px and under the side, the list and the article are a pane stack with a
back button; at a wider size the three panes sit side by side (side 190 to
250 px, list 260 to 380 px). The window opens at 1000 x 620 px.

## Background work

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
- Idle is free: no timer runs except the next refresh (and a 1 s tick while a
  download shows its progress).

## Podcasts

Episodes have a played state, an Up next queue and downloads (to
`~/Podcasts/<podcast>/`, resumed when the window starts). Play sends an audio
episode (the download, else its address) to Music's player
(`lite-music --player`, see docs/messages.md), from where it was left; it
keeps playing with the windows closed. A video, or any episode when Music is
not installed, opens in the default app.

## Widgets

Headlines (2x2, 4x2, 4x4): the newest articles with their picture or feed
icon; 4x4 puts the newest on a picture. A tap opens the article in the window.
`config.feed` (a feed id) limits it to one feed.

## MCP server

`lite-feeds --mcp`: the plugin's 16 tools (docs/mcp.md). After a change the
window and the widgets reload. `feeds_read` without an id reads the article
open in the window (`opened` in the data folder). `podcasts_play` plays in
Music's player (a video in the system's player); `podcasts_control` drives
Music's player and keeps the speed.

## Messages

`show`, `open <id>`, `refresh`, `download <id>` (a download queued by the MCP
server), and `debug click|right X Y`, `debug scroll X Y DY`, `debug type TEXT`,
`debug key enter|esc|tab|up|down` for the screenshot tests (the headless
compositor has no pointer).

## Files

- `~/.local/share/lite/feeds/feeds.db`: feeds, folders, articles, settings
  (LiteAura's tables and migrations).
- `~/.local/share/lite/feeds/settings.json`: the window's scope and folded folders.
- `~/.cache/lite/feeds/images`: pictures.
- `~/Podcasts`: downloaded episodes.

## Measurements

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

## Tests

`cargo test -p lite-feeds -p lite-feeds-core`: the core's tests, the article
converter, the model, pictures, the refresh lock, and `tests/mcp.rs`, which runs
every tool through the real server against feeds served by a small HTTP server
on 127.0.0.1 (RSS with an ETag and 304, Atom, a site with two feeds, a podcast
with episodes to download).
