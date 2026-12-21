-- lite-photos: the basic edits of a photo (dials, turns, flips, crop), kept
-- as a recipe per photo; the photo file itself is never changed.
CREATE TABLE IF NOT EXISTS photos_edits (
    user_id TEXT NOT NULL,
    item_id INTEGER NOT NULL,
    recipe TEXT NOT NULL,
    updated_at INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (user_id, item_id)
);
