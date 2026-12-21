//! The core of music: the plugin's logic without the LiteAura host, used by
//! the lite-music app. Detached from LiteAura's plugins/music by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod artwork;
pub mod covers;
pub mod discover;
pub mod enrich;
pub mod library;
pub mod paths;
pub mod radio_browser;
pub mod radio_routes;
pub mod search;
pub mod state;
pub mod store;
pub mod tags;

/// The plugin's database migrations, in order: `db.migrate(MIGRATIONS)`.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_init", include_str!("../migrations/001_init.sql")),
    ("002_opened_files", include_str!("../migrations/002_opened_files.sql")),
    ("003_discover", include_str!("../migrations/003_discover.sql")),
];
