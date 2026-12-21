-- Mail plugin: threads, flags, drafts, signatures, folder cache, incremental
-- sync state and full-text search.

-- Threading headers + flags on cached messages.
ALTER TABLE mail_messages ADD COLUMN in_reply_to TEXT NOT NULL DEFAULT '';
ALTER TABLE mail_messages ADD COLUMN references_hdr TEXT NOT NULL DEFAULT '';
ALTER TABLE mail_messages ADD COLUMN thread_id TEXT NOT NULL DEFAULT '';
ALTER TABLE mail_messages ADD COLUMN reply_to_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE mail_messages ADD COLUMN flagged INTEGER NOT NULL DEFAULT 0;
ALTER TABLE mail_messages ADD COLUMN answered INTEGER NOT NULL DEFAULT 0;
ALTER TABLE mail_messages ADD COLUMN uid_num INTEGER NOT NULL DEFAULT 0;

-- Rows cached before this migration: the UID as a number (for UID ranges)
-- and the Message-ID as their own thread until a resync fills the headers.
UPDATE mail_messages SET uid_num = CAST(uid AS INTEGER) WHERE uid GLOB '[0-9]*';
UPDATE mail_messages SET thread_id = lower(message_id) WHERE thread_id = '' AND IFNULL(message_id, '') != '';

CREATE INDEX IF NOT EXISTS idx_mail_messages_thread ON mail_messages(user_id, account_id, thread_id);
CREATE INDEX IF NOT EXISTS idx_mail_messages_msgid ON mail_messages(user_id, account_id, message_id);
CREATE INDEX IF NOT EXISTS idx_mail_messages_flagged ON mail_messages(user_id, account_id, flagged);
CREATE INDEX IF NOT EXISTS idx_mail_messages_sent ON mail_messages(user_id, account_id, folder, sent_at);

-- Incremental sync checkpoint per folder (RFC 3501 UIDVALIDITY/UIDNEXT and
-- RFC 7162 HIGHESTMODSEQ) plus the server's own counts.
ALTER TABLE mail_sync_state ADD COLUMN uidvalidity INTEGER NOT NULL DEFAULT 0;
ALTER TABLE mail_sync_state ADD COLUMN uidnext INTEGER NOT NULL DEFAULT 0;
ALTER TABLE mail_sync_state ADD COLUMN highest_modseq INTEGER NOT NULL DEFAULT 0;
ALTER TABLE mail_sync_state ADD COLUMN server_total INTEGER NOT NULL DEFAULT 0;
ALTER TABLE mail_sync_state ADD COLUMN server_unread INTEGER NOT NULL DEFAULT 0;

-- The account's folder list, refreshed from the server now and then instead
-- of on every action. `special_use` is the RFC 6154 attribute (\Archive,
-- \Drafts, \Sent, \Trash, \Junk, \All, \Flagged) when the server reports one.
CREATE TABLE IF NOT EXISTS mail_folders (
    account_id TEXT NOT NULL,
    name TEXT NOT NULL,
    user_id TEXT NOT NULL,
    special_use TEXT NOT NULL DEFAULT '',
    total INTEGER NOT NULL DEFAULT 0,
    unread INTEGER NOT NULL DEFAULT 0,
    listed_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (account_id, name)
);
CREATE INDEX IF NOT EXISTS idx_mail_folders_user ON mail_folders(user_id, account_id);

-- Compose drafts, saved locally on every autosave and mirrored to the
-- account's Drafts folder (IMAP APPEND) at most every few seconds.
CREATE TABLE IF NOT EXISTS mail_drafts (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    to_json TEXT NOT NULL DEFAULT '[]',
    cc_json TEXT NOT NULL DEFAULT '[]',
    bcc_json TEXT NOT NULL DEFAULT '[]',
    subject TEXT NOT NULL DEFAULT '',
    body_text TEXT NOT NULL DEFAULT '',
    body_html TEXT NOT NULL DEFAULT '',
    in_reply_to TEXT NOT NULL DEFAULT '',
    references_hdr TEXT NOT NULL DEFAULT '',
    reply_folder TEXT NOT NULL DEFAULT '',
    reply_uid TEXT NOT NULL DEFAULT '',
    imap_folder TEXT NOT NULL DEFAULT '',
    imap_uid TEXT NOT NULL DEFAULT '',
    remote_synced_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_mail_drafts_user ON mail_drafts(user_id, account_id, updated_at);

-- Per-account signatures (plain text and rich HTML). Kept out of
-- mail_accounts, whose rows are rewritten whole on every account save.
CREATE TABLE IF NOT EXISTS mail_signatures (
    account_id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    text TEXT NOT NULL DEFAULT '',
    html TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

-- Full-text index over the cache (external content: the text lives once,
-- in mail_messages). Kept in step by triggers; rows are only ever written
-- with INSERT ... ON CONFLICT DO UPDATE, never INSERT OR REPLACE, because a
-- REPLACE delete does not fire the delete trigger.
CREATE VIRTUAL TABLE IF NOT EXISTS mail_fts USING fts5(
    subject, from_addr, to_addr, cc_addr, body_text,
    content='mail_messages', content_rowid='rowid',
    tokenize='unicode61 remove_diacritics 2'
);

CREATE TRIGGER IF NOT EXISTS mail_fts_ai AFTER INSERT ON mail_messages BEGIN
    INSERT INTO mail_fts(rowid, subject, from_addr, to_addr, cc_addr, body_text)
    VALUES (new.rowid, new.subject, new.from_addr, new.to_addr, new.cc_addr, new.body_text);
END;

CREATE TRIGGER IF NOT EXISTS mail_fts_ad AFTER DELETE ON mail_messages BEGIN
    INSERT INTO mail_fts(mail_fts, rowid, subject, from_addr, to_addr, cc_addr, body_text)
    VALUES ('delete', old.rowid, old.subject, old.from_addr, old.to_addr, old.cc_addr, old.body_text);
END;

CREATE TRIGGER IF NOT EXISTS mail_fts_au AFTER UPDATE OF subject, from_addr, to_addr, cc_addr, body_text ON mail_messages BEGIN
    INSERT INTO mail_fts(mail_fts, rowid, subject, from_addr, to_addr, cc_addr, body_text)
    VALUES ('delete', old.rowid, old.subject, old.from_addr, old.to_addr, old.cc_addr, old.body_text);
    INSERT INTO mail_fts(rowid, subject, from_addr, to_addr, cc_addr, body_text)
    VALUES (new.rowid, new.subject, new.from_addr, new.to_addr, new.cc_addr, new.body_text);
END;

-- Backfill the index from what is already cached.
INSERT INTO mail_fts(mail_fts) VALUES ('rebuild');
