-- The YouTube library: watch history, the play queue and local playlists.
--
-- Keyed on the account id with no foreign keys: a convenience store the
-- plugin reads and writes best-effort (`src/library.rs`, which also creates
-- these tables when the migration has not run). Idempotent (PLUGINS.md §17).

CREATE TABLE IF NOT EXISTS youtube_history (
    id          TEXT PRIMARY KEY,
    user_id     TEXT NOT NULL,
    video_id    TEXT NOT NULL,
    title       TEXT NOT NULL DEFAULT '',
    channel     TEXT NOT NULL DEFAULT '',
    duration    TEXT NOT NULL DEFAULT '',
    thumbnail   TEXT NOT NULL DEFAULT '',
    watched_at  TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_youtube_history_user ON youtube_history (user_id, watched_at DESC);

CREATE TABLE IF NOT EXISTS youtube_queue (
    id          TEXT PRIMARY KEY,
    user_id     TEXT NOT NULL,
    position    INTEGER NOT NULL,
    video_id    TEXT NOT NULL,
    title       TEXT NOT NULL DEFAULT '',
    channel     TEXT NOT NULL DEFAULT '',
    duration    TEXT NOT NULL DEFAULT '',
    thumbnail   TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_youtube_queue_user ON youtube_queue (user_id, position);

CREATE TABLE IF NOT EXISTS youtube_playlists (
    id          TEXT PRIMARY KEY,
    user_id     TEXT NOT NULL,
    name        TEXT NOT NULL,
    created_at  TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS youtube_playlist_items (
    id          TEXT PRIMARY KEY,
    playlist_id TEXT NOT NULL,
    position    INTEGER NOT NULL,
    video_id    TEXT NOT NULL,
    title       TEXT NOT NULL DEFAULT '',
    channel     TEXT NOT NULL DEFAULT '',
    duration    TEXT NOT NULL DEFAULT '',
    thumbnail   TEXT NOT NULL DEFAULT '',
    added_at    TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_youtube_playlist_items ON youtube_playlist_items (playlist_id, position);
