//! The core of mail: the plugin's logic without the LiteAura host, used by
//! the lite-mail app. Detached from LiteAura's plugins/mail by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod api;
pub mod attach;
pub mod cache;
pub mod compose;
pub mod crypto;
pub mod drafts;
pub mod html;
#[cfg(any(test, feature = "fake-server"))]
pub mod fakeserver;
pub mod imap;
pub mod mail;
pub mod markup;
pub mod search;
pub mod session;
pub mod sync;

/// The plugin's database migrations, in order: `db.migrate(MIGRATIONS)`.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_init", include_str!("../migrations/001_init.sql")),
    ("002_cache", include_str!("../migrations/002_cache.sql")),
    ("003_threads_flags_drafts_fts", include_str!("../migrations/003_threads_flags_drafts_fts.sql")),
];
