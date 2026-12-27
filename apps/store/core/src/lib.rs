//! lite-store-core: the logic of Lite's app store, without any UI.
//!
//! - [`appstream`]: AppStream components from collection XML, DEP-11 YAML and
//!   metainfo files, read without libappstream;
//! - [`sources`]: where each distribution keeps that data, and opening it;
//! - [`index`]: the merged, searchable index kept on disk;
//! - [`fetch`]: downloads, [`media`]: pictures the catalogue's server has moved;
//! - [`backend`]: installing, removing and updating through PackageKit or
//!   apk-polkit-rs, found at run time on the system bus, or Lite's own apps
//!   in the user's home when neither runs;
//! - [`repo`]: Lite's package repository on this system;
//! - [`tiers`]: whether the machine can run an app (lite-hw);
//! - [`agent`]: whether a polkit agent can ask the password now;
//! - [`bus`]: the D-Bus connection the backends and `lite-polkit-agent` use;
//! - [`mock`]: test doubles of PackageKit, apk-polkit-rs and the polkit
//!   authority, served on a private bus (tests, screenshots).

pub mod agent;
pub mod appstream;
pub mod backend;
pub mod bus;
pub mod fetch;
pub mod index;
pub mod media;
pub mod mock;
pub mod repo;
pub mod sources;
pub mod tiers;

use std::path::PathBuf;

/// `~/.cache/lite/store` (or under `XDG_CACHE_HOME`).
pub fn cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".cache"))
        .join("lite/store")
}

/// The URL of Lite's catalogue in the repository.
pub fn lite_catalog_url() -> String {
    format!("{}/appstream/lite.xml.gz", fetch::repo_base())
}

/// The cached copy of Lite's catalogue, fed to the index as one more source.
pub fn lite_catalog_path() -> PathBuf {
    cache_dir().join("catalog/lite.xml.gz")
}

/// Every source for the index: Lite's catalogue first (when downloaded),
/// then the system's.
pub fn all_sources(root: &std::path::Path) -> Vec<sources::Source> {
    let mut v = Vec::new();
    let lite = lite_catalog_path();
    if lite.is_file() {
        v.push(sources::Source { path: lite.clone(), format: sources::Format::Xml, base: lite.parent().unwrap().to_path_buf() });
    }
    v.extend(sources::discover(root));
    v
}
