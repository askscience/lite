-- Screenshot plugin: the history of recent shots.
--
-- The pixels are files, not rows: the original shot is
-- `$XDG_DATA_HOME/lite/screenshot/<user>/<id>.png` and its history
-- thumbnail `<id>.jpg` (store.rs). A row carries what was captured and the
-- edit drawn over it:
--   items     JSON array of annotations (render.rs), in original pixels
--   crop      JSON {x, y, w, h} in original pixels, '' = no crop
--   saved_path absolute path of the last Save ('' = never saved)
-- Timestamps are ISO-8601 UTC ("2026-12-05T10:04:12.345Z").

CREATE TABLE IF NOT EXISTS screenshot_shots (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    mode TEXT NOT NULL DEFAULT 'full',
    source TEXT NOT NULL DEFAULT '',
    width INTEGER NOT NULL DEFAULT 0,
    height INTEGER NOT NULL DEFAULT 0,
    items TEXT NOT NULL DEFAULT '[]',
    crop TEXT NOT NULL DEFAULT '',
    saved_path TEXT NOT NULL DEFAULT '',
    by_assistant INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_screenshot_shots_user_created ON screenshot_shots(user_id, created_at);
