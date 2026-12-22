-- Per-site page zoom for the Browser window.
--
-- Ctrl +/-/0 (or the menu's zoom row) changes how large one site's pages are
-- drawn; the level is remembered per host, so the site opens at the same size
-- next time. A row exists only for hosts the user zoomed: 100% deletes it.
--
-- Keyed on `traveler_id` (the account id) with no foreign key, like
-- `browser_settings`. Idempotent (PLUGINS.md §17).

CREATE TABLE IF NOT EXISTS browser_site_zoom (
    traveler_id TEXT NOT NULL,
    host        TEXT NOT NULL,
    -- Whole percent: 100 is the normal size, clamped to [25, 500] by the plugin.
    zoom        INTEGER NOT NULL,
    updated_at  TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (traveler_id, host)
);
