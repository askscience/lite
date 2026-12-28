//! The core of feeds: the plugin's logic without the LiteAura host, used by
//! the lite-feeds app. Detached from LiteAura's plugins/feeds by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod discover;
pub mod extract;
pub mod fetch;
pub mod html;
pub mod parse;
pub mod reach;
pub mod service;
pub mod store;
pub mod suggest;

/// The plugin's database migrations, in order: `db.migrate(MIGRATIONS)`.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_init", include_str!("../migrations/001_init.sql")),
    ("002_fts", include_str!("../migrations/002_fts.sql")),
];
