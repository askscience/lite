-- Clock plugin tables. Times are epoch milliseconds (UTC), an alarm's
-- hour/minute are local wall-clock time and `next_at` is the resolved instant
-- of its next ring. `days` is a weekday bitmask (bit 0 Monday ... bit 6
-- Sunday), and 0 means "once".

CREATE TABLE IF NOT EXISTS clock_alarms (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    hour INTEGER NOT NULL,
    minute INTEGER NOT NULL,
    days INTEGER NOT NULL DEFAULT 0,
    label TEXT NOT NULL DEFAULT '',
    sound TEXT NOT NULL DEFAULT 'classic',
    snooze_min INTEGER NOT NULL DEFAULT 10,
    enabled INTEGER NOT NULL DEFAULT 1,
    next_at INTEGER,
    snoozed_until INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_clock_alarms_user ON clock_alarms(user_id);
CREATE INDEX IF NOT EXISTS idx_clock_alarms_next ON clock_alarms(enabled, next_at);

-- state: running | paused | done. While running `ends_at` is set, while
-- paused `remaining_ms` holds what is left.
CREATE TABLE IF NOT EXISTS clock_timers (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    label TEXT NOT NULL DEFAULT '',
    duration_ms INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'running',
    ends_at INTEGER,
    remaining_ms INTEGER NOT NULL DEFAULT 0,
    sound TEXT NOT NULL DEFAULT 'chime',
    created_at INTEGER NOT NULL,
    done_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_clock_timers_user ON clock_timers(user_id);
CREATE INDEX IF NOT EXISTS idx_clock_timers_due ON clock_timers(state, ends_at);

CREATE TABLE IF NOT EXISTS clock_presets (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    label TEXT NOT NULL DEFAULT '',
    duration_ms INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_clock_presets_user ON clock_presets(user_id);

-- Coordinates are stored as degrees x 10^4 (no REAL in the SDK's values).
CREATE TABLE IF NOT EXISTS clock_cities (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    name TEXT NOT NULL,
    country TEXT NOT NULL DEFAULT '',
    tz TEXT NOT NULL,
    lat_e4 INTEGER,
    lon_e4 INTEGER,
    position INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_clock_cities_user ON clock_cities(user_id, position);

-- An alarm or timer that went off. state: ringing | dismissed | snoozed |
-- missed. The top bar rings while a row is `ringing`.
CREATE TABLE IF NOT EXISTS clock_rings (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    ref_id TEXT NOT NULL,
    label TEXT NOT NULL DEFAULT '',
    sound TEXT NOT NULL DEFAULT 'classic',
    fired_at INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'ringing',
    ended_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_clock_rings_user_state ON clock_rings(user_id, state);
