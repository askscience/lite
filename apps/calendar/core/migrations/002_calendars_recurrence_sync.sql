-- Calendars (with a colour, hideable), recurring and multi-day events,
-- per-event reminders, ICS identity and CalDAV sync state.
--
-- Existing events keep working: they get the user's default "Personal"
-- calendar lazily (code assigns `calendar_id` when it is empty), an empty
-- `end_date` (= the same day), no recurrence, and a reminder 10 minutes
-- before when they are timed (the window used to raise exactly that).

CREATE TABLE IF NOT EXISTS calendar_calendars (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    name TEXT NOT NULL,
    color TEXT NOT NULL DEFAULT '#3b82f6',
    hidden INTEGER NOT NULL DEFAULT 0,
    position INTEGER NOT NULL DEFAULT 0,
    is_default INTEGER NOT NULL DEFAULT 0,
    -- CalDAV: the account and the absolute collection URL (NULL = local).
    account_id TEXT,
    remote_url TEXT,
    ctag TEXT NOT NULL DEFAULT '',
    read_only INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_calendar_calendars_user ON calendar_calendars(user_id);

-- Which calendar the event belongs to ('' = the user's default).
ALTER TABLE calendar_events ADD COLUMN calendar_id TEXT NOT NULL DEFAULT '';
-- Last day of a multi-day event ('' = same as `date`). Inclusive.
ALTER TABLE calendar_events ADD COLUMN end_date TEXT NOT NULL DEFAULT '';
-- RFC 5545 RRULE value without the "RRULE:" prefix ('' = not recurring).
ALTER TABLE calendar_events ADD COLUMN rrule TEXT NOT NULL DEFAULT '';
-- Occurrence dates removed from the series, comma separated YYYY-MM-DD.
ALTER TABLE calendar_events ADD COLUMN exdates TEXT NOT NULL DEFAULT '';
-- An override of one occurrence: the master's id and the occurrence date it
-- replaces (RECURRENCE-ID). Both '' for ordinary events and masters.
ALTER TABLE calendar_events ADD COLUMN parent_id TEXT NOT NULL DEFAULT '';
ALTER TABLE calendar_events ADD COLUMN recurrence_id TEXT NOT NULL DEFAULT '';
-- Reminders: JSON array of minutes before the start (0 = at the start).
ALTER TABLE calendar_events ADD COLUMN reminders TEXT NOT NULL DEFAULT '[]';
-- iCalendar identity (shared by a master and its overrides).
ALTER TABLE calendar_events ADD COLUMN uid TEXT NOT NULL DEFAULT '';
ALTER TABLE calendar_events ADD COLUMN sequence INTEGER NOT NULL DEFAULT 0;
-- CalDAV: resource href, its ETag, and whether local changes wait for a push.
ALTER TABLE calendar_events ADD COLUMN href TEXT NOT NULL DEFAULT '';
ALTER TABLE calendar_events ADD COLUMN etag TEXT NOT NULL DEFAULT '';
ALTER TABLE calendar_events ADD COLUMN dirty INTEGER NOT NULL DEFAULT 0;

UPDATE calendar_events SET uid = id WHERE uid = '';
UPDATE calendar_events SET reminders = '[10]' WHERE all_day = 0 AND start_time != '';

CREATE INDEX IF NOT EXISTS idx_calendar_events_user_cal ON calendar_events(user_id, calendar_id);
CREATE INDEX IF NOT EXISTS idx_calendar_events_parent ON calendar_events(parent_id);
CREATE INDEX IF NOT EXISTS idx_calendar_events_uid ON calendar_events(calendar_id, uid);

-- CalDAV accounts. The password is encrypted at rest (enc:v1:..., see
-- src/crypto.rs), never returned by any route or tool.
CREATE TABLE IF NOT EXISTS calendar_accounts (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    name TEXT NOT NULL DEFAULT '',
    url TEXT NOT NULL,
    username TEXT NOT NULL DEFAULT '',
    password TEXT NOT NULL DEFAULT '',
    sync_minutes INTEGER NOT NULL DEFAULT 15,
    last_sync TEXT NOT NULL DEFAULT '',
    last_error TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_calendar_accounts_user ON calendar_accounts(user_id);

-- Remote resources deleted locally, waiting for the DELETE to reach the server.
CREATE TABLE IF NOT EXISTS calendar_tombstones (
    calendar_id TEXT NOT NULL,
    href TEXT NOT NULL,
    etag TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (calendar_id, href)
);

-- Reminders the plugin process fired: one row per (event, occurrence, lead
-- time). The shell picks undelivered rows up and shows the banner.
CREATE TABLE IF NOT EXISTS calendar_reminders_fired (
    event_id TEXT NOT NULL,
    occurrence_date TEXT NOT NULL,
    minutes INTEGER NOT NULL,
    user_id TEXT NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    date TEXT NOT NULL DEFAULT '',
    start_time TEXT NOT NULL DEFAULT '',
    all_day INTEGER NOT NULL DEFAULT 0,
    location TEXT NOT NULL DEFAULT '',
    fire_at TEXT NOT NULL DEFAULT '',
    delivered INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (event_id, occurrence_date, minutes)
);
CREATE INDEX IF NOT EXISTS idx_calendar_reminders_user ON calendar_reminders_fired(user_id, delivered);
