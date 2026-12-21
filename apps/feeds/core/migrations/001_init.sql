-- Feeds plugin: subscriptions (news and podcasts), their items, folders and
-- per-user settings. Timestamps are ISO-8601 UTC ("2026-12-05T10:04:12.345Z"),
-- so they sort as text.

CREATE TABLE IF NOT EXISTS feeds_folders (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    name TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_feeds_folders_user ON feeds_folders(user_id);

-- One subscription. `kind` is 'news' or 'podcast' (detected from the items).
-- `keep_days` / `keep_items` 0 = the user's default. `next_fetch_at` drives the
-- background refresh; `error_count` its backoff.
CREATE TABLE IF NOT EXISTS feeds_feeds (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    url TEXT NOT NULL,
    site_url TEXT NOT NULL DEFAULT '',
    title TEXT NOT NULL DEFAULT '',
    custom_title TEXT NOT NULL DEFAULT '',
    description TEXT NOT NULL DEFAULT '',
    icon_url TEXT NOT NULL DEFAULT '',
    folder_id TEXT,
    kind TEXT NOT NULL DEFAULT 'news',
    language TEXT NOT NULL DEFAULT '',
    etag TEXT NOT NULL DEFAULT '',
    last_modified TEXT NOT NULL DEFAULT '',
    last_fetch_at TEXT,
    last_ok_at TEXT,
    next_fetch_at TEXT,
    error TEXT NOT NULL DEFAULT '',
    error_count INTEGER NOT NULL DEFAULT 0,
    notify INTEGER NOT NULL DEFAULT 0,
    full_text INTEGER NOT NULL DEFAULT 0,
    keep_days INTEGER NOT NULL DEFAULT 0,
    keep_items INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE(user_id, url)
);

CREATE INDEX IF NOT EXISTS idx_feeds_feeds_next ON feeds_feeds(next_fetch_at);

-- One article or episode. `summary` / `content` / `full_content` hold the raw
-- HTML from the feed (and the extracted page); the window gets it sanitized.
-- `sort_at` = published date, or the first fetch when the feed has none.
-- Podcast state: `position` (seconds), `played`, `queue_pos` (NULL = not
-- queued), `download_state` ('' | queued | downloading | done | error).
-- `notified` 0 = a new item of a feed with notifications on, not shown yet.
CREATE TABLE IF NOT EXISTS feeds_items (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    feed_id TEXT NOT NULL,
    guid TEXT NOT NULL,
    url TEXT NOT NULL DEFAULT '',
    title TEXT NOT NULL DEFAULT '',
    author TEXT NOT NULL DEFAULT '',
    summary TEXT NOT NULL DEFAULT '',
    content TEXT NOT NULL DEFAULT '',
    full_content TEXT NOT NULL DEFAULT '',
    image_url TEXT NOT NULL DEFAULT '',
    published_at TEXT,
    sort_at TEXT NOT NULL,
    fetched_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    read INTEGER NOT NULL DEFAULT 0,
    read_at TEXT,
    starred INTEGER NOT NULL DEFAULT 0,
    enclosure_url TEXT NOT NULL DEFAULT '',
    enclosure_type TEXT NOT NULL DEFAULT '',
    enclosure_length INTEGER NOT NULL DEFAULT 0,
    duration INTEGER NOT NULL DEFAULT 0,
    position REAL NOT NULL DEFAULT 0,
    played INTEGER NOT NULL DEFAULT 0,
    played_at TEXT,
    download_path TEXT NOT NULL DEFAULT '',
    download_state TEXT NOT NULL DEFAULT '',
    download_progress REAL NOT NULL DEFAULT 0,
    queue_pos INTEGER,
    notified INTEGER NOT NULL DEFAULT 1,
    UNIQUE(feed_id, guid)
);

CREATE INDEX IF NOT EXISTS idx_feeds_items_user_sort ON feeds_items(user_id, sort_at);
CREATE INDEX IF NOT EXISTS idx_feeds_items_feed_sort ON feeds_items(feed_id, sort_at);
CREATE INDEX IF NOT EXISTS idx_feeds_items_unread ON feeds_items(user_id, read);

-- Items removed by retention, so a feed that still lists them does not bring
-- them back. Rows older than half a year are dropped.
CREATE TABLE IF NOT EXISTS feeds_gone (
    feed_id TEXT NOT NULL,
    guid TEXT NOT NULL,
    gone_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (feed_id, guid)
);

CREATE TABLE IF NOT EXISTS feeds_settings (
    user_id TEXT PRIMARY KEY,
    refresh_minutes INTEGER NOT NULL DEFAULT 30,
    keep_days INTEGER NOT NULL DEFAULT 30,
    keep_items INTEGER NOT NULL DEFAULT 300,
    speed REAL NOT NULL DEFAULT 1.0,
    mark_on_scroll INTEGER NOT NULL DEFAULT 1,
    proxy_images INTEGER NOT NULL DEFAULT 1
);
