-- YouTube and video podcasts in Videos.
--
-- `videos_youtube_signals`: what the YouTube ranker learns from (each watch
-- and search, newest last), replayed into its model after a restart. The
-- first load per user also copies the YouTube plugin's `youtube_history`
-- here once (read-only on that table; `videos_settings.youtube_import`
-- marks it done). Trimmed to the newest 500 rows per user.
--
-- `videos_podcast_subs`: the video podcasts each user follows.
-- `videos_podcast_feeds`: feed key -> feed URL for every podcast opened, so
-- an episode id (`podcast:<feed key>/<guid key>`) resolves after a restart.
-- Shared by all users: it only maps a key to a public URL and a title.

CREATE TABLE IF NOT EXISTS videos_youtube_signals (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id TEXT NOT NULL,
    -- 'watch' or 'search'
    kind TEXT NOT NULL,
    video_id TEXT NOT NULL DEFAULT '',
    title TEXT NOT NULL DEFAULT '',
    channel TEXT NOT NULL DEFAULT '',
    query TEXT NOT NULL DEFAULT '',
    at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_videos_youtube_signals_user ON videos_youtube_signals (user_id, id);

CREATE TABLE IF NOT EXISTS videos_podcast_subs (
    user_id TEXT NOT NULL,
    feed_key TEXT NOT NULL,
    url TEXT NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    author TEXT NOT NULL DEFAULT '',
    artwork TEXT NOT NULL DEFAULT '',
    added_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (user_id, feed_key)
);

CREATE TABLE IF NOT EXISTS videos_podcast_feeds (
    feed_key TEXT PRIMARY KEY,
    url TEXT NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    artwork TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
