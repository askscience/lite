# lite-videos

Videos: your own videos and free, legal streaming in one player, YouTube
included.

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
- YouTube plays through yt-dlp, which the app downloads and updates
  (Settings › YouTube).
- The Continue watching widget and the MCP tools (`lite-videos --mcp`).

Needs `ffmpeg` (and `ffprobe`) at run time.

Ported from LiteAura's `videos` plugin: see PORTING.md.
