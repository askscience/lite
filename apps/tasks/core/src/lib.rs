//! The core of tasks: the plugin's logic without the LiteAura host, used by
//! the lite-tasks app. Detached from LiteAura's plugins/tasks by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod dates;
pub mod input;
pub mod parse;
pub mod search;
pub mod store;

/// The plugin's database migrations, in order: `db.migrate(MIGRATIONS)`.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_init", include_str!("../migrations/001_init.sql")),
];
