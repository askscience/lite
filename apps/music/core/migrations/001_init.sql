-- Music plugin schema: the local library index, playlists, favourites, play
-- history and the radio stations the user kept or played. Everything is
-- per user (`user_id`). The audio files themselves are never written: tag
-- values found online live in the `mb_*` columns beside the file's own tags.

CREATE TABLE IF NOT EXISTS music_folders (
    user_id TEXT NOT NULL,
    path TEXT NOT NULL,
    added_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (user_id, path)
);

CREATE TABLE IF NOT EXISTS music_settings (
    user_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (user_id, key)
);

CREATE TABLE IF NOT EXISTS music_tracks (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    path TEXT NOT NULL,
    folder TEXT NOT NULL DEFAULT '',
    file_size INTEGER NOT NULL DEFAULT 0,
    file_mtime INTEGER NOT NULL DEFAULT 0,
    ext TEXT NOT NULL DEFAULT '',
    title TEXT NOT NULL DEFAULT '',
    artist TEXT NOT NULL DEFAULT '',
    album TEXT NOT NULL DEFAULT '',
    album_artist TEXT NOT NULL DEFAULT '',
    genre TEXT NOT NULL DEFAULT '',
    year INTEGER NOT NULL DEFAULT 0,
    track_no INTEGER NOT NULL DEFAULT 0,
    disc_no INTEGER NOT NULL DEFAULT 0,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    bitrate INTEGER NOT NULL DEFAULT 0,
    cover TEXT NOT NULL DEFAULT '',
    mb_title TEXT NOT NULL DEFAULT '',
    mb_artist TEXT NOT NULL DEFAULT '',
    mb_album TEXT NOT NULL DEFAULT '',
    mb_year INTEGER NOT NULL DEFAULT 0,
    mb_release TEXT NOT NULL DEFAULT '',
    mb_cover TEXT NOT NULL DEFAULT '',
    looked_up INTEGER NOT NULL DEFAULT 0,
    play_count INTEGER NOT NULL DEFAULT 0,
    last_played TEXT,
    added_at TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE (user_id, path)
);

CREATE INDEX IF NOT EXISTS idx_music_tracks_user_album ON music_tracks(user_id, album);
CREATE INDEX IF NOT EXISTS idx_music_tracks_user_artist ON music_tracks(user_id, artist);
CREATE INDEX IF NOT EXISTS idx_music_tracks_user_folder ON music_tracks(user_id, folder);

CREATE TABLE IF NOT EXISTS music_favorites (
    user_id TEXT NOT NULL,
    track_id TEXT NOT NULL,
    added_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (user_id, track_id)
);

CREATE TABLE IF NOT EXISTS music_plays (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id TEXT NOT NULL,
    track_id TEXT NOT NULL,
    played_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_music_plays_user ON music_plays(user_id, played_at);

CREATE TABLE IF NOT EXISTS music_playlists (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    name TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS music_playlist_items (
    playlist_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    track_id TEXT NOT NULL,
    PRIMARY KEY (playlist_id, position)
);

CREATE TABLE IF NOT EXISTS music_lookups (
    user_id TEXT NOT NULL,
    key TEXT NOT NULL,
    found INTEGER NOT NULL DEFAULT 0,
    data TEXT NOT NULL DEFAULT '{}',
    looked_up_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (user_id, key)
);

CREATE TABLE IF NOT EXISTS music_stations (
    user_id TEXT NOT NULL,
    stationuuid TEXT NOT NULL,
    name TEXT NOT NULL DEFAULT '',
    stream_url TEXT NOT NULL DEFAULT '',
    favicon TEXT NOT NULL DEFAULT '',
    tags TEXT NOT NULL DEFAULT '',
    country TEXT NOT NULL DEFAULT '',
    codec TEXT NOT NULL DEFAULT '',
    bitrate INTEGER NOT NULL DEFAULT 0,
    favorite INTEGER NOT NULL DEFAULT 0,
    play_count INTEGER NOT NULL DEFAULT 0,
    last_played TEXT,
    added_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (user_id, stationuuid)
);
