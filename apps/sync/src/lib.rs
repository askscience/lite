//! lite-sync: settings, themes, AI services and what the browser knows, the same on a
//! person's own computers.
//!
//! What it says and to whom is in lite-sync-core (`core/`), the network in lite-sync-net
//! (`net/`); here is the service around them:
//!
//! - [`watch`]: the files that change here.
//! - [`service`]: what runs while sync is on.
//!
//! docs/sync.md explains the whole.

pub mod service;
pub mod watch;

pub use lite_sync_net::{hand, lan, net, now, shop};
