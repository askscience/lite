-- Photos plugin schema: the library index (one row per photo or video
-- file), user albums, favourites (a flag on the item), the trash (items
-- moved to the Files trash keep their row with where they came from), the
-- reverse-geocoded place names of photo locations, and the folders and
-- settings of each user. The photo files themselves are only ever moved
-- (trash) or have their EXIF orientation rewritten (lossless rotation).

CREATE TABLE IF NOT EXISTS photos_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id TEXT NOT NULL,
    path TEXT NOT NULL,
    folder TEXT NOT NULL DEFAULT '',
    name TEXT NOT NULL DEFAULT '',
    ext TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL DEFAULT 'photo',
    file_size INTEGER NOT NULL DEFAULT 0,
    file_mtime INTEGER NOT NULL DEFAULT 0,
    taken_at TEXT NOT NULL DEFAULT '',
    taken_ts INTEGER NOT NULL DEFAULT 0,
    date_source TEXT NOT NULL DEFAULT 'file',
    offset_min INTEGER,
    width INTEGER NOT NULL DEFAULT 0,
    height INTEGER NOT NULL DEFAULT 0,
    orientation INTEGER NOT NULL DEFAULT 1,
    rotation INTEGER NOT NULL DEFAULT 0,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    make TEXT NOT NULL DEFAULT '',
    model TEXT NOT NULL DEFAULT '',
    lens TEXT NOT NULL DEFAULT '',
    focal_mm REAL,
    f_number REAL,
    exposure TEXT NOT NULL DEFAULT '',
    iso INTEGER,
    lat REAL,
    lon REAL,
    alt REAL,
    place_key TEXT NOT NULL DEFAULT '',
    favorite INTEGER NOT NULL DEFAULT 0,
    added_at INTEGER NOT NULL DEFAULT 0,
    trashed_at INTEGER,
    trash_path TEXT,
    offline INTEGER NOT NULL DEFAULT 0,
    UNIQUE (user_id, path)
);

CREATE INDEX IF NOT EXISTS idx_photos_items_taken ON photos_items (user_id, taken_ts);
CREATE INDEX IF NOT EXISTS idx_photos_items_added ON photos_items (user_id, added_at);
CREATE INDEX IF NOT EXISTS idx_photos_items_place ON photos_items (user_id, place_key);

CREATE TABLE IF NOT EXISTS photos_albums (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id TEXT NOT NULL,
    name TEXT NOT NULL,
    cover_id INTEGER,
    created_at INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_photos_albums_user ON photos_albums (user_id);

CREATE TABLE IF NOT EXISTS photos_album_items (
    album_id INTEGER NOT NULL,
    item_id INTEGER NOT NULL,
    added_at INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (album_id, item_id)
);

CREATE INDEX IF NOT EXISTS idx_photos_album_items_item ON photos_album_items (item_id);

-- Place names are public map data, shared by every user: one row per
-- grid cell of about 5 km (`place_key`).
CREATE TABLE IF NOT EXISTS photos_places (
    cell TEXT PRIMARY KEY,
    lat REAL NOT NULL,
    lon REAL NOT NULL,
    name TEXT NOT NULL DEFAULT '',
    region TEXT NOT NULL DEFAULT '',
    country TEXT NOT NULL DEFAULT '',
    country_code TEXT NOT NULL DEFAULT '',
    looked_up_at INTEGER NOT NULL DEFAULT 0,
    failed INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS photos_folders (
    user_id TEXT NOT NULL,
    path TEXT NOT NULL,
    PRIMARY KEY (user_id, path)
);

CREATE TABLE IF NOT EXISTS photos_settings (
    user_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (user_id, key)
);
