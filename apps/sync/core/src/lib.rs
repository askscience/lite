//! Sync between a person's own computers: everything but the network.
//!
//! - [`config`]: what the user chose, kept in `~/.config/lite/sync.json`.
//! - [`status`]: what the service tells a settings page, and what it can be asked.
//!
//! With the `engine` feature (the service, `lite-sync`):
//!
//! - [`crypto`]: a computer's keys, sealed and signed documents.
//! - [`group`]: which computers belong together, and the keys only they have.
//! - [`clock`], [`doc`]: stamps, records and merging.
//! - [`items`]: what may travel, key by key, and the files it lives in; [`ai`] and
//!   [`browser`] are the items with rules of their own.
//! - [`pair`]: the code, the two proofs and the number to compare.
//! - [`store`]: what the service keeps, and one computer's side of an exchange.
//! - [`shelf`]: what a computer and lite-sync-server say to each other; [`depot`] is
//!   the server's side of it.
//! - [`paper`]: the recovery code.
//! - [`jar`]: sign-ins handed to another computer, once.
//!
//! docs/sync.md explains the whole, and who can see what.

pub mod config;
pub mod id;
pub mod status;

#[cfg(feature = "engine")]
pub mod ai;
#[cfg(feature = "engine")]
pub mod browser;
#[cfg(feature = "engine")]
pub mod clock;
#[cfg(feature = "engine")]
pub mod crypto;
#[cfg(feature = "engine")]
pub mod depot;
#[cfg(feature = "engine")]
pub mod doc;
#[cfg(feature = "engine")]
pub mod group;
#[cfg(feature = "engine")]
pub mod items;
#[cfg(feature = "engine")]
pub mod jar;
#[cfg(feature = "engine")]
pub mod pair;
#[cfg(feature = "engine")]
pub mod paper;
#[cfg(feature = "engine")]
pub mod shelf;
#[cfg(feature = "engine")]
pub mod store;
