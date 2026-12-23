//! lite-sync: settings and themes the same on a person's own computers.
//!
//! What it says and to whom is in lite-sync-core (`core/`); here is the network and the
//! service around it:
//!
//! - [`net`]: the iroh endpoint, one exchange, the two sides of a pairing.
//! - [`lan`]: how computers find each other on the local network.
//! - [`watch`]: the files that change here.
//! - [`service`]: what runs while sync is on.
//!
//! docs/sync.md explains the whole.

pub mod lan;
pub mod net;
pub mod service;
pub mod watch;

/// Now, in ms since 1970.
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}
