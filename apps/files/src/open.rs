//! Opening a file in the app of its type: `lite_core::open`, the resolver every
//! app of Lite uses (docs/default-apps.md).

pub use lite_core::mime::of as mime_of;
pub use lite_core::open::{choose, open, Apps, DesktopApp};

/// Files' own entry: what it opens (archives, fonts) it shows in its preview.
pub const FILES: &str = "lite-files.desktop";
