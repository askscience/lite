# Videos

The Videos window plays the user's own videos and free, legal streaming.

- **The user's videos**: `videos_search` finds them (titles, shows, file
  names) and lists views (`continue` for what they were watching, `recent`,
  `favorites`, `unwatched`, `films`). `videos_play` plays them and resumes
  where they left off: `show` alone plays the next episode to watch;
  `season`/`episode` pick one. Files anywhere in their home play through
  `path` even when they are not in the library.
- **Free videos online**: `videos_discover` searches the Internet Archive
  (public-domain feature films, cartoons, documentaries, classic TV, silent
  films), PeerTube, Wikimedia Commons and NASA. Play results with
  `videos_play { discover_ids }`. Netflix, Disney+ and other paid services
  are not here: they open in the Browser.
- **Lists**: `videos_lists` keeps videos in Watch later (seen ones leave it
  on their own) and in lists the user names.
- **Control**: `videos_control` pauses, seeks, skips, changes volume and
  speed, turns subtitles on or off and enters or leaves full screen;
  `videos_now_playing` says what is on.
- **Library**: `videos_library` shows the folders (by default `~/Videos`)
  and scans them. Files the player cannot read as they are (MKV, AVI, HEVC)
  are converted once with ffmpeg; the window shows the progress.

Prefer the user's own videos when they name something they have; go to
`videos_discover` when they ask for something to watch in general or name a
classic film that is not in their library.
