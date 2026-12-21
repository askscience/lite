-- Files opened from the Files app (or by the assistant) that live outside the
-- library folders are indexed so they can be streamed by id, but flagged so
-- they stay out of the library views and the scan does not drop them.
ALTER TABLE music_tracks ADD COLUMN external INTEGER NOT NULL DEFAULT 0;
