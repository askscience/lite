//! The core of calendar: the plugin's logic without the LiteAura host, used by
//! the lite-calendar app. Detached from LiteAura's plugins/calendar by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod caldav;
pub mod crypto;
pub mod date;
pub mod ics;
pub mod reminders;
pub mod rrule;
pub mod search;
pub mod store;
pub mod transfer;

/// The plugin's database migrations, in order: `db.migrate(MIGRATIONS)`.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_init", include_str!("../migrations/001_init.sql")),
    ("002_calendars_recurrence_sync", include_str!("../migrations/002_calendars_recurrence_sync.sql")),
];
