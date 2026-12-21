//! The core of editor: the plugin's logic without the LiteAura host, used by
//! the lite-editor app. Detached from LiteAura's plugins/editor by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod edits;
pub mod fsx;
pub mod store;

/// The plugin's database migrations, in order: `db.migrate(MIGRATIONS)`.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_init", include_str!("../migrations/001_init.sql")),
];
