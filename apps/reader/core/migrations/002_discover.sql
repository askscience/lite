-- Reader Discover: the OPDS catalogues a user added by URL, and the books
-- downloaded from a source (so search results can say "already in your
-- library" and open the copy instead of downloading again).
--
-- `password` is `enc:v1:<hex>` (AES-256-GCM, key file `data/reader.key`);
-- it is only ever sent to the catalogue's own origin.

CREATE TABLE IF NOT EXISTS reader_catalogs (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    url TEXT NOT NULL,
    username TEXT NOT NULL DEFAULT '',
    password TEXT NOT NULL DEFAULT '',
    search_template TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (user_id, url)
);

-- `source` is `gutenberg`, `standard` or `catalog:<id>`; `source_id` the
-- book's id there (Gutenberg number, Standard Ebooks path, OPDS entry id).
CREATE TABLE IF NOT EXISTS reader_downloads (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    source TEXT NOT NULL,
    source_id TEXT NOT NULL,
    book_id TEXT NOT NULL,
    url TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (user_id, source, source_id)
);

CREATE INDEX IF NOT EXISTS idx_reader_downloads_book ON reader_downloads(book_id);
