-- The photo editor (formerly the Image plugin) lives in Photos now.
--
-- `images` holds the pictures open in the editor: a base (`bytes`) plus a
-- non-destructive edit history (`history`), the pixels at the undo position
-- cached in `head`, the live dials (`adjust`) and look (`look`), and the
-- untouched upload in `original`. Buffers come last so the small columns are
-- read from the row's first page (see src/editor/legacy_migrations/009, 010).
--
-- A user who had the Image plugin already has this table, at this exact
-- schema (Image's migrations 001-010, kept in src/editor/legacy_migrations
-- for the editor's tests): Photos takes it over as it is.
CREATE TABLE IF NOT EXISTS images (
    id          TEXT PRIMARY KEY,
    user_id     TEXT NOT NULL,
    title       TEXT NOT NULL DEFAULT 'Untitled',
    width       INTEGER NOT NULL DEFAULT 0,
    height      INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at  TEXT NOT NULL DEFAULT (datetime('now')),
    format      TEXT NOT NULL DEFAULT 'png',
    orig_width  INTEGER NOT NULL DEFAULT 0,
    orig_height INTEGER NOT NULL DEFAULT 0,
    look        TEXT,
    adjust      TEXT,
    history     TEXT,
    base_width  INTEGER NOT NULL DEFAULT 0,
    base_height INTEGER NOT NULL DEFAULT 0,
    head        BLOB,
    bytes       BLOB NOT NULL,
    original    BLOB NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_images_user ON images(user_id, updated_at DESC);
