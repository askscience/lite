# lite-music

Music: your own music library, internet radio and free, legal streaming in one player that
keeps playing with the window closed. The sound goes through
[lite-audio](../../audio/README.md) (symphonia decoders, ALSA through the kernel interface,
HTTP streams).

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-music                # the window
lite-music /path/song.mp3 # play a file (a running window takes it)
lite-music --player       # the player process (started by itself when needed)
lite-music --widgets      # the desktop widgets process (Now playing)
lite-music --mcp          # the MCP server
```

## Use

Keys: Space play/pause, Left and Right seek 10 s, Ctrl+Left and Ctrl+Right
previous and next, Ctrl+Up and Ctrl+Down the volume, Ctrl+F search, Esc and
Backspace back, Ctrl+Q quit.

Touch: a tap clicks, a finger held still and lifted is the right click, a swipe up or down
scrolls, and a sideways move (or holding, then moving) drags
([lite-ui](../../docs/lite-ui.md#touch-screens)).

### The window

- **Home**: a hero of the track that is playing, which gives the window its picture
  (else Audius' trending, else the last played; a large picture is asked of the service), and
  shelves: recently played albums, recently added, stations of the user's
  country, Discover. Shelves page with their arrows; nothing rotates by
  itself.
- **Library** (the rail, icons only under 700 px): Albums, Artists, Songs,
  Genres, Folders, Playlists, Favourites, Recently played. An album, artist,
  genre, playlist or folder opens its page with Play all and Shuffle.
- **Songs**: number, title, artist, length, the favourite star and a menu:
  play, play next, add to queue, add to playlist, go to album or artist,
  remove from the playlist, download (Discover tracks whose licence allows
  it), the source page. A right click opens the same menu.
- **Playlists**: new, rename, delete, add and remove tracks.
- **Search** (the bar, Ctrl+F): titles, artists, albums, genres and file names,
  300 ms after the last key.
- **Radio**: Popular in a country (the user's by default, a menu for the
  others or worldwide), genres, Favourites and Recent; a card tunes in, its menu
  keeps or drops a favourite. The in-stream title shows under the station.
- **Discover**: Audius (trending, playlists), the Internet Archive (live
  concerts, 78 rpm records, netlabels) and Jamendo (with the user's own client
  ID, saved in Settings), by genre and mood. Tracks stream; playing them
  stores them, so they work in the queue and the favourites like files.
- **Genres and moods** are in the menu of the button beside the search
  (`lite_ui::pinned`). The one in use shows as a chip with a cross; the user
  pins the ones to keep at hand and can save a search ("Miles Davis") among
  them: they stay in one line that scrolls sideways, in the user's order.
  Nothing is pinned at the start. The Archive takes genres only, Audius
  playlists neither: picking one there goes to Audius' trending. On Radio and
  Discover the line starts with the country or the source (menus) and the lists
  or views, folded into one menu in a narrow window. Kept in
  `~/.config/lite/pins/lite-music.json`.
- **Player bar**: cover, title, artist or station, previous, play, next,
  shuffle, repeat (off, all, one), favourite, the progress (drag to seek),
  mute and volume, the queue. Under 700 px it is a mini player (a progress
  line, cover, play and next) that opens Now playing.
- **Now playing**: the big cover, the controls and the progress; the queue
  panel (right side, a page under 700 px) with jump, remove, move up and
  down, clear.
- **Settings**: library folders (added with the file chooser), online
  lookups, the Jamendo client ID; Rescan and Read every file again in the
  toolbar.

Covers are decoded off the window's thread (JPEG at a DCT scale), cut to the
size drawn, kept in a 6 MB LRU and on disk in `~/.cache/lite/music/thumbs`
(40 MB at most). The progress bar repaints its own area four times a second
while playing and shown; nothing is painted while paused.

### Widget

Now playing: 1x1 the cover and play; 2x2 the cover full-bleed with the title
and play; 4x2 cover, titles, progress, previous, play, next and the star; 4x4
the same with Up next, or the cover full-bleed for a station or an empty
queue. With the player stopped it shows what it would resume, else the last
played. Its buttons drive the player directly. While playing it repaints
only the progress strip, once a second; paused it does nothing.

## Files and settings

The library is `~/Music` and the folders added in Settings. An indexer thread
reads the tags with lofty (title, artists, album, genre, year, track and disc,
duration, bitrate, the embedded front cover, else a `cover.jpg` or
`folder.png` beside the files) into `~/.local/share/lite/music/music.db`
(LiteAura's tables and migrations). It runs at the lowest CPU and I/O
priority (nice 19, idle I/O class), sleeps as long as each batch took, is
incremental, and after the first scan follows the folders with inotify,
scanning again three seconds after the last change; while nothing changes it
sleeps in `poll`.

- `~/.local/share/lite/music/`: `music.db` (library, playlists, favourites, stations,
  settings), `queue.json`, `player.json` (volume, modes, place) and `window.json`.
- `~/.cache/lite/music`: covers and thumbnails.
- `$XDG_RUNTIME_DIR/lite/music-player.json`: the player's state.
- `~/.config/lite/pins/lite-music.json`: the pinned genres, moods and searches.
- `~/.config/lite/audio.conf`: the sound output (see lite-audio).

## Messages

`show`, `open <path>`, `refresh`, `refresh recent`, `scan`, `scan full`,
`roots` and `player <json>`; `debug …` for tests (`section`, `lib`, `album
name|artist`, `artist`, `search`, `now`, `queue`, `settings`, `radio`,
`menu`, `scroll`, `click x y`, `rclick x y`, `hero`).

## MCP

`lite-music --mcp`: the plugin's 20 tools and `music_pins`
([docs/mcp.md](../../docs/mcp.md#lite-music)): the library (search, browse, playlists,
favourites, folders and scans, tags, MusicBrainz lookups), playback through the player (play,
queue, control, stop, now playing), the radio (search, play, favourites) and Discover (search,
play, download).

## Needs

The package depends on the fonts (Roboto, DejaVu) and `lite-icons`; `alsa-utils` (`aplay`, the last audio
output) and `xdg-utils` are recommended ([packages.toml](../../packaging/packages.toml)).

## Build

```sh
cargo build --release -p lite-music
cargo test -p lite-music -p lite-music-core -p lite-audio
scripts/package.sh lite-music
```

The engine's tests play generated tones into the null and WAV sinks; nothing is heard.
`LITE_AUDIO=null` does the same for the whole app.

### Three processes

- **The player** (`lite-music --player`, bus name `lite-music-player`) holds
  the queue and the engine. Every command (from the window, the widget, the
  MCP server, Feeds) starts it when it is not running. It writes its state to
  `$XDG_RUNTIME_DIR/lite/music-player.json` and sends `player <json>` to the
  window and the widgets on every change; it sleeps in `poll` while the sound
  just goes on, and leaves after ten minutes stopped. The commands and the
  state are in [docs/messages.md](../../docs/messages.md#the-music-player).
- **The window** browses and sends commands. Closing it does not stop the
  music; opening it again shows what plays.
- **The widgets** draw the Now playing card from the same state.

The queue (`queue.json`), volume, modes and place (`player.json`) are kept in
`~/.local/share/lite/music/`, so a new player resumes where the last one was.

See [docs/apps.md](../../docs/apps.md#lite-music). Ported from LiteAura's `music`
plugin: see PORTING.md. Licensed under GPL-3.0, like LiteAura.
