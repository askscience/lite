-- Bookmarked folders in the Files sidebar (src/bookmarks.rs).
--
-- `path` is home-relative (or `@volumes/<id>/...` for a drive), the same form
-- the REST routes use. `position` orders the sidebar. No foreign key on
-- `owner`, like file_shares.

CREATE TABLE IF NOT EXISTS file_bookmarks (
    owner      TEXT NOT NULL,
    path       TEXT NOT NULL,
    name       TEXT NOT NULL DEFAULT '',
    position   INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (owner, path)
);
