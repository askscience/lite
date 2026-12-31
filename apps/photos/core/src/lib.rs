//! The core of photos: the plugin's logic without the LiteAura host, used by
//! the lite-photos app. Detached from LiteAura's plugins/photos by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod doubt;
pub mod edit;
pub mod library;
pub mod media;
pub mod meta;
pub mod ops;
pub mod paths;
pub mod places;
pub mod search;
pub mod store;
pub mod thumbs;

/// The plugin's database migrations, in order: `db.migrate(MIGRATIONS)`.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_init", include_str!("../migrations/001_init.sql")),
    ("002_editor", include_str!("../migrations/002_editor.sql")),
    ("003_edits", include_str!("../migrations/003_edits.sql")),
    ("004_kept", include_str!("../migrations/004_kept.sql")),
];
