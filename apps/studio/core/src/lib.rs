//! The core of studio: the plugin's logic without the LiteAura host, used by
//! the lite-studio app. Detached from LiteAura's plugins/studio by
//! scripts/port-plugin.py; this copy is now Lite's own.

pub mod ahead;
pub mod audio;
pub mod catalog;
pub mod clip;
pub mod dj;
pub mod dsp;
pub mod edit;
pub mod ending;
pub mod engine;
pub mod files;
pub mod fx;
pub mod grid;
pub mod live;
pub mod mix;
pub mod ring;
pub mod pick;
pub mod plug;
pub mod mods;
pub mod notefx;
pub mod onset;
pub mod route;
pub mod rt;
pub mod scope;
pub mod share;
pub mod stem;
pub mod store;
pub mod stretch;
pub mod strip;
pub mod voices;
pub mod keys;
pub mod midi;
pub mod rec;
pub mod sound;
pub mod wav;

/// The plugin's database migrations, in order: `db.migrate(MIGRATIONS)`.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_init", include_str!("../migrations/001_init.sql")),
    ("002_arrangements", include_str!("../migrations/002_arrangements.sql")),
    ("003_presets", include_str!("../migrations/003_presets.sql")),
];
