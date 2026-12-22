-- Videos plugin schema: the local library index, where each video was left
-- off, favourites, lists ("Watch later" and the user's own) and the videos
-- streamed from Discover. Everything is per user (`user_id`). The video files
-- themselves are never written.

CREATE TABLE IF NOT EXISTS videos_folders (
    user_id TEXT NOT NULL,
    path TEXT NOT NULL,
    added_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (user_id, path)
);

CREATE TABLE IF NOT EXISTS videos_settings (
    user_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (user_id, key)
);

-- One row per video: a file of the library (`source = ''`), a file opened
-- from elsewhere (`external = 1`, kept out of the library views) or a video
-- streamed from Discover (`source` = 'archive', 'peertube', 'commons',
-- 'nasa', with a pseudo path `discover:<source>:<source_id>` and the stream
-- URL in `remote_url`).
CREATE TABLE IF NOT EXISTS videos_items (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    path TEXT NOT NULL,
    folder TEXT NOT NULL DEFAULT '',
    file_size INTEGER NOT NULL DEFAULT 0,
    file_mtime INTEGER NOT NULL DEFAULT 0,
    ext TEXT NOT NULL DEFAULT '',
    title TEXT NOT NULL DEFAULT '',
    show TEXT NOT NULL DEFAULT '',
    season INTEGER NOT NULL DEFAULT 0,
    episode INTEGER NOT NULL DEFAULT 0,
    year INTEGER NOT NULL DEFAULT 0,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    width INTEGER NOT NULL DEFAULT 0,
    height INTEGER NOT NULL DEFAULT 0,
    container TEXT NOT NULL DEFAULT '',
    vcodec TEXT NOT NULL DEFAULT '',
    acodec TEXT NOT NULL DEFAULT '',
    -- JSON list of the text subtitle streams inside the file.
    subs TEXT NOT NULL DEFAULT '[]',
    probed INTEGER NOT NULL DEFAULT 0,
    position_ms INTEGER NOT NULL DEFAULT 0,
    watched INTEGER NOT NULL DEFAULT 0,
    play_count INTEGER NOT NULL DEFAULT 0,
    last_played TEXT,
    external INTEGER NOT NULL DEFAULT 0,
    source TEXT NOT NULL DEFAULT '',
    source_id TEXT NOT NULL DEFAULT '',
    remote_url TEXT NOT NULL DEFAULT '',
    artwork_url TEXT NOT NULL DEFAULT '',
    author TEXT NOT NULL DEFAULT '',
    description TEXT NOT NULL DEFAULT '',
    license TEXT NOT NULL DEFAULT '',
    license_url TEXT NOT NULL DEFAULT '',
    page_url TEXT NOT NULL DEFAULT '',
    captions_url TEXT NOT NULL DEFAULT '',
    added_at TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE (user_id, path)
);

CREATE INDEX IF NOT EXISTS idx_videos_items_user_show ON videos_items(user_id, show);
CREATE INDEX IF NOT EXISTS idx_videos_items_user_folder ON videos_items(user_id, folder);
CREATE INDEX IF NOT EXISTS idx_videos_items_user_played ON videos_items(user_id, last_played);

CREATE TABLE IF NOT EXISTS videos_favorites (
    user_id TEXT NOT NULL,
    video_id TEXT NOT NULL,
    added_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (user_id, video_id)
);

-- Lists: `kind = 'later'` is the one "Watch later" list every user has
-- (made on first use), `kind = 'user'` the lists they name themselves.
CREATE TABLE IF NOT EXISTS videos_lists (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    name TEXT NOT NULL,
    kind TEXT NOT NULL DEFAULT 'user',
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS videos_list_items (
    list_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    video_id TEXT NOT NULL,
    PRIMARY KEY (list_id, position)
);
