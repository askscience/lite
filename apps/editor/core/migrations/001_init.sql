-- Editor plugin schema (self-contained).
--
-- editor_recent: files the user opened or saved, newest first in the window's
--   Recent menu and in `editor_list_open`.
-- editor_tabs: the window's open tabs, so they come back after the window or
--   the page is closed, and so the assistant can see what is open. `draft`
--   holds the text of a tab with unsaved changes.
-- editor_pending: files the assistant asked to open; the window drains the
--   queue when it mounts and after an assistant turn.

CREATE TABLE IF NOT EXISTS editor_recent (
    user_id TEXT NOT NULL,
    path TEXT NOT NULL,
    opened_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, path)
);

CREATE INDEX IF NOT EXISTS idx_editor_recent_user ON editor_recent(user_id, opened_at DESC);

CREATE TABLE IF NOT EXISTS editor_tabs (
    user_id TEXT NOT NULL,
    tab_id TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    path TEXT,
    title TEXT,
    language TEXT,
    dirty INTEGER NOT NULL DEFAULT 0,
    base_mtime INTEGER,
    cursor INTEGER,
    active INTEGER NOT NULL DEFAULT 0,
    eol TEXT,
    encoding TEXT,
    draft TEXT,
    updated_at INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (user_id, tab_id)
);

CREATE TABLE IF NOT EXISTS editor_pending (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id TEXT NOT NULL,
    path TEXT NOT NULL,
    line INTEGER,
    created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_editor_pending_user ON editor_pending(user_id, id);
