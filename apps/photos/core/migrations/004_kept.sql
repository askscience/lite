-- lite-photos: photos the library asked about (blurred, dark, nearly the same as
-- another) and that were kept.
CREATE TABLE IF NOT EXISTS photos_kept (
    user_id TEXT NOT NULL,
    item_id INTEGER NOT NULL,
    PRIMARY KEY (user_id, item_id)
);
