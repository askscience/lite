-- Recorder plugin: voice memos. The audio is a plain file in the user's
-- home (`path`, absolute); this table holds what the file cannot.
--
-- `state`: 'recording' while chunks arrive, 'ready' once finished (or
-- recovered after a crash). `chunks` is the number of chunks appended, so a
-- retried upload is recognised and not written twice.
-- `tags` is lowercase, space-separated with a leading and trailing space
-- (" idea work ") so one tag is matched with LIKE '% tag %'.
-- `words` is the word-timed transcript as JSON `[[word, start, end], ...]`
-- (seconds); `transcript` its plain text, for search.
-- `transcript_state`: '' (none), 'running', 'done', 'failed'.
-- `peaks` is the waveform as JSON `{ "rate": 20, "min": [...], "max": [...] }`
-- (int8 buckets, `rate` per second), '' until known.
-- Timestamps are ISO-8601 UTC ("2026-12-05T10:04:12.345Z").

CREATE TABLE IF NOT EXISTS recorder_recordings (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    path TEXT NOT NULL,
    mime TEXT NOT NULL DEFAULT 'audio/webm',
    size INTEGER NOT NULL DEFAULT 0,
    duration REAL NOT NULL DEFAULT 0,
    state TEXT NOT NULL DEFAULT 'recording',
    chunks INTEGER NOT NULL DEFAULT 0,
    tags TEXT NOT NULL DEFAULT '',
    transcript TEXT NOT NULL DEFAULT '',
    words TEXT NOT NULL DEFAULT '',
    transcript_lang TEXT NOT NULL DEFAULT '',
    transcript_state TEXT NOT NULL DEFAULT '',
    transcript_error TEXT NOT NULL DEFAULT '',
    peaks TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_recorder_user_created ON recorder_recordings(user_id, created_at);

-- Per-user settings: where recordings go (home-relative), where exports
-- go, and whether a finished recording is transcribed on its own.
CREATE TABLE IF NOT EXISTS recorder_settings (
    user_id TEXT PRIMARY KEY,
    folder TEXT NOT NULL DEFAULT 'Recordings',
    export_folder TEXT NOT NULL DEFAULT 'Music',
    auto_transcribe INTEGER NOT NULL DEFAULT 1
);
