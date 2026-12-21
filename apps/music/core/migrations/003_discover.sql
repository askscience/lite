-- Discover: tracks streamed from free, legal sources (Audius, the Internet
-- Archive, Jamendo) become rows of `music_tracks` the first time the user
-- plays, queues, stars or keeps one in a playlist, so the queue, favourites,
-- playlists and the play history take them like files. Such a row has a
-- `source` ('audius', 'archive', 'jamendo'), the id the source gives it, a
-- pseudo path `discover:<source>:t:<source_id>` (unique per user, never a
-- file), `external = 1` (kept out of the library views and the scan) and
-- `looked_up = 1` (never sent to MusicBrainz). Local files keep `source = ''`.
--
-- The user's own Jamendo client ID lives in `music_settings` under the key
-- `jamendo_client_id` (per user; no new table needed).
ALTER TABLE music_tracks ADD COLUMN source TEXT NOT NULL DEFAULT '';
ALTER TABLE music_tracks ADD COLUMN source_id TEXT NOT NULL DEFAULT '';
ALTER TABLE music_tracks ADD COLUMN remote_url TEXT NOT NULL DEFAULT '';
ALTER TABLE music_tracks ADD COLUMN artwork_url TEXT NOT NULL DEFAULT '';
ALTER TABLE music_tracks ADD COLUMN license TEXT NOT NULL DEFAULT '';
ALTER TABLE music_tracks ADD COLUMN license_url TEXT NOT NULL DEFAULT '';
ALTER TABLE music_tracks ADD COLUMN page_url TEXT NOT NULL DEFAULT '';
ALTER TABLE music_tracks ADD COLUMN downloadable INTEGER NOT NULL DEFAULT 0;

CREATE INDEX IF NOT EXISTS idx_music_tracks_user_source ON music_tracks(user_id, source);
