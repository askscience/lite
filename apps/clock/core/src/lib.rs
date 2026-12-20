//! The core of clock: the plugin's logic without the LiteAura host, used by
//! the lite-clock app. Detached from LiteAura's plugins/clock by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod cities;
pub mod input;
pub mod store;
pub mod time;

/// The plugin's database migrations, in order: `db.migrate(MIGRATIONS)`.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_init", include_str!("../migrations/001_init.sql")),
];
