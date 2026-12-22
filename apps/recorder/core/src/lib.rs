//! The core of recorder: the plugin's logic without the LiteAura host, used by
//! the lite-recorder app. Detached from LiteAura's plugins/recorder by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod files;
pub mod flac;
pub mod media;
pub mod ops;
pub mod pcm;
pub mod search;
pub mod store;
pub mod transcribe;
pub mod transcript;
pub mod whisper;

/// The plugin's database migrations, in order: `db.migrate(MIGRATIONS)`.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_init", include_str!("../migrations/001_init.sql")),
];
