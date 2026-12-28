//! The core of notes: the plugin's logic without the LiteAura host, used by
//! the lite-notes app. Detached from LiteAura's plugins/notes by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod search;
pub mod store;
pub mod sync;
pub mod text;

/// The plugin's database migrations, in order: `db.migrate(MIGRATIONS)`.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_init", include_str!("../migrations/001_init.sql")),
    ("002_fts", include_str!("../migrations/002_fts.sql")),
];
