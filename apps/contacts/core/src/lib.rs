//! The core of contacts: the plugin's logic without the LiteAura host, used by
//! the lite-contacts app. Detached from LiteAura's plugins/contacts by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod birthdays;
pub mod carddav;
pub mod crypto;
pub mod dupes;
pub mod home;
pub mod model;
pub mod ops;
pub mod photo;
pub mod search;
pub mod store;
pub mod text;
pub mod vcard;

/// The plugin's database migrations, in order: `db.migrate(MIGRATIONS)`.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_init", include_str!("../migrations/001_init.sql")),
];
