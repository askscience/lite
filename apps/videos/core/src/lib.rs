//! The core of videos: the plugin's logic without the LiteAura host, used by
//! the lite-videos app. Detached from LiteAura's plugins/videos by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod discover;
pub mod library;
pub mod media;
pub mod paths;
pub mod search;
pub mod state;
pub mod store;
pub mod subs;
pub mod ytdlp;

/// The plugin's database migrations, in order: `db.migrate(MIGRATIONS)`.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_init", include_str!("../migrations/001_init.sql")),
    ("002_youtube_podcasts", include_str!("../migrations/002_youtube_podcasts.sql")),
];
