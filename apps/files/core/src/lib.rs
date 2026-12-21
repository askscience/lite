//! The core of files: the plugin's logic without the LiteAura host, used by
//! the lite-files app. Detached from LiteAura's plugins/files by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod actions;
pub mod archive;
pub mod bookmarks;
pub mod fs_util;
pub mod preview;
pub mod share;
pub mod volumes;

/// The plugin's database migrations, in order: `db.migrate(MIGRATIONS)`.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_file_shares", include_str!("../migrations/001_file_shares.sql")),
    ("002_file_bookmarks", include_str!("../migrations/002_file_bookmarks.sql")),
];
