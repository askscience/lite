//! The core of lite-browser: LiteAura's Browser plugin without its host.
//! History, bookmarks, downloads, settings, per-site zoom, the
//! related-news shelf, link previews, the password vault, imports from other
//! browsers, ad blocking and the address bar's suggestions. The page engine
//! (Qt WebEngine) and the window live in the app.
//!
//! Detached from LiteAura's plugins/browser by scripts/port-plugin.py and by
//! hand: the modules that used the plugin context keep their SQL and take
//! [`host::PluginCtx`], a SQLite file of the app's own.

pub mod bookmarks;
pub mod downloads;
pub mod fetch;
pub mod filter;
pub mod history;
pub mod host;
pub mod http;
pub mod import;
pub mod news;
pub mod preview;
pub mod search;
pub mod settings;
pub mod share;
pub mod sites;
pub mod suggest;
pub mod target;
pub mod vault;
pub mod widevine;
pub mod zoom;

/// The one user of a Lite desktop, where LiteAura's code takes a user id.
pub const USER: &str = "local";

/// LiteAura's migrations, run in order on the app's database.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("002_peakd_history", include_str!("../migrations/002_peakd_history.sql")),
    ("003_browser_settings", include_str!("../migrations/003_browser_settings.sql")),
    ("004_browser_downloads", include_str!("../migrations/004_browser_downloads.sql")),
    ("005_browser_search_engine", include_str!("../migrations/005_browser_search_engine.sql")),
    ("006_browser_bookmarks", include_str!("../migrations/006_browser_bookmarks.sql")),
    ("007_browser_passwords", include_str!("../migrations/007_browser_passwords.sql")),
    ("008_liteaura_history", include_str!("../migrations/008_liteaura_history.sql")),
    ("009_browser_site_zoom", include_str!("../migrations/009_browser_site_zoom.sql")),
];
