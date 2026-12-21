-- Reader plugin: the library, reading positions, bookmarks, highlights and
-- the reading settings.
--
-- A location in a book is `(chapter, offset)`: the chapter's index in the
-- reading order and a character offset in that chapter's text (the
-- `textContent` of the sanitized chapter). `fraction` is how far into the
-- chapter that is (0..1) and `progress` how far into the whole book.
-- Timestamps are ISO-8601 UTC ("2026-12-05T10:04:12.345Z").

CREATE TABLE IF NOT EXISTS reader_books (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    path TEXT NOT NULL,
    format TEXT NOT NULL DEFAULT 'epub',
    title TEXT NOT NULL DEFAULT '',
    authors TEXT NOT NULL DEFAULT '',
    series TEXT NOT NULL DEFAULT '',
    series_index REAL,
    language TEXT NOT NULL DEFAULT '',
    publisher TEXT NOT NULL DEFAULT '',
    description TEXT NOT NULL DEFAULT '',
    identifier TEXT NOT NULL DEFAULT '',
    published TEXT NOT NULL DEFAULT '',
    chapters INTEGER NOT NULL DEFAULT 0,
    words INTEGER NOT NULL DEFAULT 0,
    has_cover INTEGER NOT NULL DEFAULT 0,
    size INTEGER NOT NULL DEFAULT 0,
    mtime INTEGER NOT NULL DEFAULT 0,
    hidden INTEGER NOT NULL DEFAULT 0,
    missing INTEGER NOT NULL DEFAULT 0,
    error TEXT NOT NULL DEFAULT '',
    pos_chapter INTEGER NOT NULL DEFAULT 0,
    pos_offset INTEGER NOT NULL DEFAULT 0,
    pos_fraction REAL NOT NULL DEFAULT 0,
    progress REAL NOT NULL DEFAULT 0,
    finished INTEGER NOT NULL DEFAULT 0,
    added_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    opened_at TEXT,
    UNIQUE (user_id, path)
);

CREATE INDEX IF NOT EXISTS idx_reader_books_user_opened ON reader_books(user_id, opened_at);

CREATE TABLE IF NOT EXISTS reader_bookmarks (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    book_id TEXT NOT NULL,
    chapter INTEGER NOT NULL DEFAULT 0,
    offset INTEGER NOT NULL DEFAULT 0,
    progress REAL NOT NULL DEFAULT 0,
    label TEXT NOT NULL DEFAULT '',
    excerpt TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_reader_bookmarks_book ON reader_bookmarks(book_id);

CREATE TABLE IF NOT EXISTS reader_highlights (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    book_id TEXT NOT NULL,
    chapter INTEGER NOT NULL DEFAULT 0,
    start_offset INTEGER NOT NULL DEFAULT 0,
    end_offset INTEGER NOT NULL DEFAULT 0,
    quote TEXT NOT NULL DEFAULT '',
    note TEXT NOT NULL DEFAULT '',
    color TEXT NOT NULL DEFAULT 'yellow',
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_reader_highlights_book ON reader_highlights(book_id);

CREATE TABLE IF NOT EXISTS reader_settings (
    user_id TEXT PRIMARY KEY,
    settings TEXT NOT NULL DEFAULT '{}',
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
