# lite-videos

Videos: your own videos and free, legal streaming in one player, YouTube included. ffmpeg
decodes, the picture goes to a Wayland subsurface, the sound to lite-audio.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-videos [FILE...]     # the window (plays the files or addresses given)
lite-videos --widgets     # the Continue watching widget
lite-videos --mcp         # the MCP server
```

## Use

- Home (hero, shelves), Library, Discover (YouTube, the Internet
  Archive, PeerTube, Wikimedia Commons, NASA, TED, video podcasts), Lists,
  search.
- YouTube's topics and the categories of the free sources are in the menu of the
  button beside the search (`lite_ui::pinned`); the user pins the ones to keep
  at hand and can save a search among them
  (`~/.config/lite/pins/lite-videos.json`).
- The player: ffmpeg decodes, the picture goes to a Wayland subsurface,
  the sound to lite-audio; VA-API where there is a GPU; subtitles; full
  screen. See [docs/video.md](../../docs/video.md).
- Back from the player does not stop it: the video goes on in a box in a corner of the
  window while one browses, searches or changes page. A click on it brings the player back;
  play and close are under the picture; dragged, it goes to the nearest corner and stays
  there the next time. Another video chosen takes its place.
- YouTube plays through yt-dlp, which the app downloads and updates
  (Settings › YouTube).
- On the session bus (MPRIS) it says what plays, with its cover: the dock, the media keys and
  other programs can pause it, go on and skip.
- The Continue watching widget.

In the player: Space or K play and pause, Left and Right (or J and L) skip 10 s, Up and Down
the volume (the wheel over the picture too), F full screen, M mute, C the subtitles, Shift+N
and Shift+P the next and previous video, Esc or Backspace back to the pages, the video going on
in its corner (Space there plays and pauses). Elsewhere: Ctrl+F search,
Ctrl+O open files, Esc or Backspace back, the arrows and Page Up and Down scroll. Ctrl+Q quits.
A right click on a card opens its menu (Watch later, lists, favourite, the show).

Touch: a tap clicks, a finger held still and lifted is the right click, a swipe up or down
scrolls, and a sideways move (or holding, then moving) drags
([lite-ui](../../docs/lite-ui.md#touch-screens)).

## Files and settings

- `~/.local/share/lite/videos/`: `videos.db` (library, lists, watch positions, settings),
  `window.json`, `bin/yt-dlp` (the app's own copy).
- `~/.cache/lite/videos`: thumbnails.
- `$XDG_RUNTIME_DIR/lite/videos-state.json`: what plays, for the MCP server and the widget.
- `~/.config/lite/pins/lite-videos.json`: the pinned topics and searches.
- `LITE_YTDLP` names another yt-dlp; see [docs/video.md](../../docs/video.md#youtube).

## Messages

`show`, `refresh`, `scan`, `scan full`, `open <json paths>`, `play <json>` and `control <json>`
(from the MCP server); `debug …` for tests.

## MCP

`lite-videos --mcp`: `videos_search`, `videos_play`, `videos_discover`, `videos_control`,
`videos_now_playing`, `videos_lists`, `videos_library` and `videos_pins`.

## Needs

`ffmpeg` and `ffprobe`. The package depends on `ffmpeg` and `curl`; `alsa-utils` and
`xdg-utils` are recommended ([packages.toml](../../packaging/packages.toml)).

For YouTube, yt-dlp: the app downloads and updates its own (Settings › YouTube), the zipapp
where Python 3.9 or newer is installed, else the standalone build.

## Build

```sh
cargo build --release -p lite-videos
cargo test -p lite-videos -p lite-videos-core
scripts/package.sh lite-videos
```

See [docs/apps.md](../../docs/apps.md#lite-videos). Ported from LiteAura's `videos`
plugin: see PORTING.md. Licensed under GPL-3.0, like LiteAura.
