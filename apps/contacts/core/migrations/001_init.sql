-- Contacts plugin: the address book (self-contained schema, `contacts_*`).
--
-- Multi-valued fields (emails, phones, addresses, urls, groups) are JSON
-- arrays on the row: `[{"label":"work","value":"a@b.c"}]`, addresses
-- `[{"label":"home","street":"…","city":"…","region":"…","postal_code":"…",
-- "country":"…"}]`, groups `["Family","Work"]`.
-- `birthday` is "YYYY-MM-DD", or "--MM-DD" when the year is unknown.
-- `search_text` is the accent-folded, lowercase haystack the search matches.
-- `sort_family` / `sort_given` are the folded keys of the two sort orders.
-- CardDAV: `account_id` links a contact to a `contacts_accounts` row, with the
-- server's `remote_href` / `remote_etag`; `dirty` = local changes to upload.

CREATE TABLE IF NOT EXISTS contacts_contacts (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    uid TEXT NOT NULL,
    prefix TEXT NOT NULL DEFAULT '',
    given_name TEXT NOT NULL DEFAULT '',
    middle_name TEXT NOT NULL DEFAULT '',
    family_name TEXT NOT NULL DEFAULT '',
    suffix TEXT NOT NULL DEFAULT '',
    nickname TEXT NOT NULL DEFAULT '',
    display_name TEXT NOT NULL DEFAULT '',
    company TEXT NOT NULL DEFAULT '',
    department TEXT NOT NULL DEFAULT '',
    title TEXT NOT NULL DEFAULT '',
    birthday TEXT NOT NULL DEFAULT '',
    notes TEXT NOT NULL DEFAULT '',
    favorite INTEGER NOT NULL DEFAULT 0,
    emails TEXT NOT NULL DEFAULT '[]',
    phones TEXT NOT NULL DEFAULT '[]',
    addresses TEXT NOT NULL DEFAULT '[]',
    urls TEXT NOT NULL DEFAULT '[]',
    groups_json TEXT NOT NULL DEFAULT '[]',
    photo BLOB,
    photo_rev INTEGER NOT NULL DEFAULT 0,
    search_text TEXT NOT NULL DEFAULT '',
    sort_family TEXT NOT NULL DEFAULT '',
    sort_given TEXT NOT NULL DEFAULT '',
    account_id TEXT,
    remote_href TEXT,
    remote_etag TEXT,
    dirty INTEGER NOT NULL DEFAULT 0,
    birthday_notified TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_contacts_contacts_user ON contacts_contacts(user_id, sort_family);
CREATE INDEX IF NOT EXISTS idx_contacts_contacts_uid ON contacts_contacts(user_id, uid);
CREATE INDEX IF NOT EXISTS idx_contacts_contacts_account ON contacts_contacts(account_id, remote_href);

-- CardDAV accounts. `password` is `enc:v1:<hex>` (AES-256-GCM, key file
-- `data/contacts.key`). `addressbook_url` is the discovered collection.
CREATE TABLE IF NOT EXISTS contacts_accounts (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    label TEXT NOT NULL DEFAULT '',
    url TEXT NOT NULL,
    username TEXT NOT NULL DEFAULT '',
    password TEXT NOT NULL DEFAULT '',
    addressbook_url TEXT NOT NULL DEFAULT '',
    last_sync TEXT NOT NULL DEFAULT '',
    last_error TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

-- Contacts deleted locally that still exist on a CardDAV server: the next
-- sync deletes them there.
CREATE TABLE IF NOT EXISTS contacts_tombstones (
    account_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    href TEXT NOT NULL,
    etag TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (account_id, href)
);

-- Per-user preferences.
CREATE TABLE IF NOT EXISTS contacts_settings (
    user_id TEXT PRIMARY KEY,
    birthday_reminders INTEGER NOT NULL DEFAULT 1,
    sort_order TEXT NOT NULL DEFAULT 'family'
);
