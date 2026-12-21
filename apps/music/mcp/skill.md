# Music plugin: agent tools

Music is one player for the user's own music library (files in `~/Music`
and any folders they added), for internet radio (the Radio Browser
directory) and for free, legal streaming (Discover). Playback runs in a
background player process (`lite-music --player`), started when needed, that
keeps playing with the Music window closed; these tools tell it what to play
and read what it plays. Track ids come from `music_search`, `music_browse` and
`music_playlists`.

## Playing the library

- `music_play`: play music from the library, replacing the queue. Name what to play with one of: `track_ids` (string array), `discover_ids` (ids from `music_discover`, see below), `playlist` (id or name), `album` (with `artist` to disambiguate), `artist`, `genre`, `folder` (`~/Music/Jazz`), `favorites: true`, `view` (`"recent"`, `"top"` most played, `"added"` newest), `query` (free text over titles, artists, albums), `path` / `paths` (an audio file or folder anywhere in the user's home, e.g. `"Downloads/song.mp3"`; it plays even when it is not in the library). Add `shuffle: true` to shuffle, `start` to begin at an index. Nothing named plays the whole library. Names match loosely.
  `music_play {"album":"Kind of Blue"}`
  `music_play {"artist":"Nina Simone","shuffle":true}`
  `music_play {"favorites":true,"shuffle":true}`
  `music_play {"path":"Downloads/live-set.flac"}`
- `music_queue`: add to the queue without interrupting; the same selection, plus `position: "next"` to play it after the current track (default: at the end).
  `music_queue {"query":"Teardrop","position":"next"}`
- `music_control`: `command` is `pause`, `resume`, `toggle`, `next`, `previous`, `seek` (seconds, or `"+30"`/`"-10"`), `volume` (0 to 100, or `"+10"`/`"-10"`), `mute`, `unmute`, `shuffle` (true/false), `repeat` (`"off"`, `"all"`, `"one"`). Works for radio too (pause, volume, mute).
  `music_control {"command":"volume","value":30}`
  `music_control {"command":"next"}`
- `music_stop`: stop whatever plays (track or station). `music_stop {}`
- `music_now_playing`: what plays now: kind (`track`/`station`/`none`), state (`playing`, `paused`, `loading`, `stopped`), title, artist, album or station (with its `stream_title`), position, duration, volume, shuffle, repeat, queue length. `none` when the player is not running.

## Browsing and searching

- `music_search`: `{ query, limit? }`; returns tracks (with ids), albums and artists.
- `music_browse`: `view` is `summary` (counts and folders), `artists`, `albums` (narrow with `artist`, `genre`), `songs` (narrow with `artist`, `album`, `genre`), `genres`, `folders` (a `folder`'s sub-folders and tracks), `favorites`, `recent`, `top`, `added`.

## Favourites and playlists

- `music_favorite`: `{ track_ids?, on? }`; without ids it is the track playing now ("I love this song" means `on: true`).
- `music_playlists`: all playlists, or `{ playlist }` for one playlist's tracks.
- `music_playlist_create`: `{ name }` plus an optional selection like `music_play` to fill it (`album`, `artist`, `genre`, `query`, `track_ids`, `favorites`).
  `music_playlist_create {"name":"Road trip","artist":"Daft Punk"}`
- `music_playlist_edit`: `{ playlist, op }` with `op` = `rename` (`name`), `add` (selection, optional `position`), `remove` (`positions` from 0 or `track_ids`), `move` (`from`, `to`), `delete`. Confirm with the user before deleting a playlist.

## The library itself

- `music_library`: folders, track counts and scan state. `scan: true` rescans (incremental; `full: true` re-reads every file; the open window's indexer scans in the background, otherwise the scan runs at once and `scanned` gives its counts), `add_folders` / `remove_folders` change which folders are indexed (`~/...` in the user's home, or under /media, /mnt), `online_lookup` turns filling missing tags and covers from MusicBrainz on or off. When `music_play` says the library is empty, look here.
- `music_lookup`: look tracks (`track_ids`, or an `album` with `artist`, or the track playing now) up on MusicBrainz and the Cover Art Archive now. What it finds is shown in the library but the files stay untouched.
- `music_write_tags`: write tags into the user's file (`track_id` or the track playing now; `title`, `artist`, `album`, `album_artist`, `genre`, `year`, `track_no`, `disc_no`, or `apply_found: true` for what the lookup found). This changes the user's file: only do it when the user asked to save or fix the tags.

## Radio

- `music_radio_play`: tune in a station. `query` (a station name), `tag` (a genre: "jazz", "news", "classical"), `stationuuid` (from a search) or `favorite` (one of the user's favourite stations, by name).
  `music_radio_play {"query":"BBC World Service"}`
  `music_radio_play {"tag":"jazz"}`
- `music_radio_search`: `{ query?, tag?, country?, language?, limit? }`; stations ranked by votes, each with `stationuuid`.
- `music_radio_stations`: `{ list: "favorites" | "recent" }`.
- `music_radio_favorite`: `{ stationuuid?, on? }`; without a uuid it is the station playing now.

## Discover: free, legal streaming

Music the user does not own, streamed for free with the artists' or the rights holders' permission. Three sources:

- **Audius** (`source: "audius"`, the default): independent artists publish there for anyone to stream. Trending tracks, genres, moods, playlists, search. Streaming only, never downloaded.
- **Internet Archive** (`source: "archive"`): the Live Music Archive (`collection: "live"`, thousands of concerts by bands that allow taping, e.g. the Grateful Dead), 78 rpm records (`"78rpm"`), netlabels (`"netlabels"`) and community audio (`"audio"`). Results are items (a concert, an album); their tracks play one after another.
- **Jamendo** (`source: "jamendo"`): Creative Commons music. Only when the user saved their own Jamendo client ID in the Music settings (none ships with Lite). Without it, say so once and use Audius or the Archive; never ask the user to paste the key in the chat.

Suggestions follow the user's language where the source can (Jamendo lyrics language, Archive language field), with a fallback to everything.

- `music_discover`: `{ source?, query?, genre?, mood?, view?, collection?, id?, limit? }`. `genre`: ambient, blues, classical, electronic, folk, hiphop, jazz, lofi, metal, pop, reggae, rock, soundtrack, world. `mood`: relaxed, happy, sad, energetic, romantic, dark, epic (Audius and Jamendo). `view`: `trending`, `playlists` (Audius), `featured` (Jamendo), `live` (Archive concerts). `id`: a collection id from an earlier result, to list its tracks. Returns `tracks` (`id` like `audius:t:...`, title, artist, duration, licence, downloadable) and `collections` (`archive:i:...`, `audius:p:...`).
- Play results with `music_play { discover_ids: [...] }` (track ids, or a collection id for a whole concert or playlist); `music_queue` takes `discover_ids` too. Streamed tracks then sit in the same queue as the user's files and can be starred and put in playlists (`music_favorite`, `music_playlist_*` with the track ids `music_play` returns).
- `music_download`: `{ id }` (a discover track id, or a streamed track's id; none: the one playing). Saves it in `~/Music/<Artist>/<Album or Discover>/` with its tags and licence and adds it to the library, only when the licence allows it: Jamendo tracks marked downloadable, Archive items under Creative Commons or public domain. Audius and stream-only Archive items (such as Grateful Dead soundboards) refuse; say so plainly.

Examples:
- "metti un po' di jazz rilassante" / "put on some relaxing jazz" (nothing like it in the library, or the user wants something new): `music_discover {"genre":"jazz","mood":"relaxed"}`, then `music_play {"discover_ids":["audius:t:...","audius:t:..."]}` with the ids it returned.
- "trova concerti dal vivo dei Grateful Dead" / "find live Grateful Dead concerts": `music_discover {"source":"archive","collection":"live","query":"Grateful Dead"}`; list a few (date, venue) and play the one the user picks with `music_play {"discover_ids":["archive:i:gd77-05-08..."]}`.
- "scarica questa canzone" / "download this song" while a streamed track plays: `music_download {}`.

## Choosing

"Play some music" or "play my music" is the library (`music_play`, maybe `shuffle`); "put on the radio", a station name or "a jazz station" is the radio (`music_radio_play`). When the user names an artist, album or song, try the library first; if it has nothing, offer Discover (free streaming) or the radio. "Something new", "free music", "live concerts" and moods or genres the library lacks are Discover. Use `music_search` when the request is vague or to get ids before queueing or building a playlist.
