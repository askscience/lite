-- Full-text index of the notes (SQLite FTS5), kept in step by the plugin's
-- code on every write (no triggers). Its own file: on a SQLite built without
-- FTS5 only this migration fails, the notes keep working and search falls
-- back to LIKE. The plugin rebuilds the index at load when it is out of step.

CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(
    note_id UNINDEXED,
    user_id UNINDEXED,
    title,
    body,
    tags,
    tokenize = 'unicode61 remove_diacritics 2'
);
