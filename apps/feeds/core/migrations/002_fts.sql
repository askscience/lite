-- Full-text index of the items (SQLite FTS5), kept in step by the plugin's
-- code (no triggers). Its own file: on a SQLite without FTS5 only this
-- migration fails and search falls back to LIKE.

CREATE VIRTUAL TABLE IF NOT EXISTS feeds_items_fts USING fts5(
    item_id UNINDEXED,
    user_id UNINDEXED,
    title,
    body,
    tokenize = 'unicode61 remove_diacritics 2'
);
