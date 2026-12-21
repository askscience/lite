//! The core of reader: the plugin's logic without the LiteAura host, used by
//! the lite-reader app. Detached from LiteAura's plugins/reader by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod book;
pub mod css;
pub mod discover;
pub mod epub_write;
pub mod html;
pub mod library;
pub mod markdown;
pub mod paths;
pub mod reading;
pub mod reflow;
pub mod search;
pub mod store;

/// The plugin's database migrations, in order: `db.migrate(MIGRATIONS)`.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_init", include_str!("../migrations/001_init.sql")),
    ("002_discover", include_str!("../migrations/002_discover.sql")),
    ("003_arxiv", include_str!("../migrations/003_arxiv.sql")),
];
