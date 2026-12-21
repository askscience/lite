-- Reader Discover, arXiv: the categories a user follows ("latest in
-- cs.LG" lists in the window). `category` is an arXiv category (`cs.LG`)
-- or archive (`math`).

CREATE TABLE IF NOT EXISTS reader_arxiv_follows (
    user_id TEXT NOT NULL,
    category TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (user_id, category)
);
